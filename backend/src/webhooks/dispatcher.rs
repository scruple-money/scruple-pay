use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::auth::crypto::{decrypt_secret, generate_delivery_id};
use crate::config::AppConfig;
use crate::db::models::WebhookDeliveryRow;
use crate::db::repo;
use crate::error::{AppError, AppResult};
use crate::webhooks::signing::{sign_webhook_payload, EVENT_WEBHOOK_TEST};
use crate::webhooks::ssrf::build_ssrf_safe_client;

/// Backoff delays (seconds) after failed attempts 1..=7 (attempt 8 transitions to `dead`).
const RETRY_BACKOFF_SECS: [i64; 7] = [30, 120, 600, 1_800, 7_200, 21_600, 43_200];
const MAX_ATTEMPTS: i64 = 8;
const MAX_RESPONSE_SNIPPET_BYTES: usize = 1024;

#[derive(Clone)]
pub struct WebhookDispatcher {
    db: SqlitePool,
    config: Arc<AppConfig>,
}

impl WebhookDispatcher {
    pub fn new(db: SqlitePool, config: Arc<AppConfig>) -> Self {
        Self { db, config }
    }

    /// Enqueue a webhook delivery for every enabled webhook on `store_id` subscribed to `event_type`.
    pub async fn enqueue_event(
        &self,
        store_id: &str,
        invoice_id: Option<&str>,
        event_type: &str,
        data: Value,
    ) -> AppResult<usize> {
        let webhooks = repo::list_webhooks_for_store(&self.db, store_id).await?;
        let mut enqueued = 0usize;

        for wh in webhooks {
            if wh.enabled == 0 {
                continue;
            }
            let events: Vec<String> = serde_json::from_str(&wh.events_json).unwrap_or_default();
            if !events.iter().any(|e| e == event_type) {
                continue;
            }

            let delivery_id = generate_delivery_id();
            let envelope = json!({
                "id": delivery_id,
                "event": event_type,
                "created_at": repo::now_rfc3339(),
                "store_id": store_id,
                "data": data,
            });
            let payload_json = serde_json::to_string(&envelope)
                .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;

            repo::create_webhook_delivery(
                &self.db,
                &delivery_id,
                &wh.id,
                store_id,
                invoice_id,
                event_type,
                &payload_json,
                MAX_ATTEMPTS,
            )
            .await?;
            enqueued += 1;
        }

        Ok(enqueued)
    }

    /// Create and immediately attempt a signed `webhook.test` delivery.
    pub async fn send_test_event(
        &self,
        store_id: &str,
        webhook_id: &str,
    ) -> AppResult<WebhookDeliveryRow> {
        let wh = repo::get_webhook_for_store(&self.db, store_id, webhook_id)
            .await?
            .ok_or_else(|| AppError::not_found("WEBHOOK_NOT_FOUND", "Webhook not found"))?;

        let delivery_id = generate_delivery_id();
        let envelope = json!({
            "id": delivery_id,
            "event": EVENT_WEBHOOK_TEST,
            "created_at": repo::now_rfc3339(),
            "store_id": store_id,
            "data": {
                "message": "ScruplePay webhook test delivery"
            }
        });
        let payload_json = serde_json::to_string(&envelope)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;

        let delivery = repo::create_webhook_delivery(
            &self.db,
            &delivery_id,
            &wh.id,
            store_id,
            None,
            EVENT_WEBHOOK_TEST,
            &payload_json,
            1, // Test events are single-attempt
        )
        .await?;

        self.deliver_once(&delivery).await
    }

    /// Clone an existing delivery payload into a fresh delivery record and attempt immediately.
    pub async fn redeliver(
        &self,
        store_id: &str,
        delivery_id: &str,
    ) -> AppResult<WebhookDeliveryRow> {
        let original = repo::get_webhook_delivery_for_store(&self.db, store_id, delivery_id)
            .await?
            .ok_or_else(|| {
                AppError::not_found("DELIVERY_NOT_FOUND", "Webhook delivery not found")
            })?;

        let new_id = generate_delivery_id();
        // Update the `id` field inside the JSON envelope if present so receivers see a unique delivery id.
        let payload_json = match serde_json::from_str::<Value>(&original.payload_json) {
            Ok(mut v) => {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("id".to_string(), Value::String(new_id.clone()));
                }
                serde_json::to_string(&v).unwrap_or(original.payload_json.clone())
            }
            Err(_) => original.payload_json.clone(),
        };

        let fresh = repo::create_webhook_delivery(
            &self.db,
            &new_id,
            &original.webhook_id,
            store_id,
            original.invoice_id.as_deref(),
            &original.event_type,
            &payload_json,
            MAX_ATTEMPTS,
        )
        .await?;

        self.deliver_once(&fresh).await
    }

    /// Execute one delivery attempt for a given `WebhookDeliveryRow` and persist the result.
    pub async fn deliver_once(
        &self,
        delivery: &WebhookDeliveryRow,
    ) -> AppResult<WebhookDeliveryRow> {
        let attempt = delivery.attempt + 1;
        let Some(webhook) = repo::get_webhook_by_id(&self.db, &delivery.webhook_id).await? else {
            let now = repo::now_rfc3339();
            return repo::update_webhook_delivery_result(
                &self.db,
                &delivery.id,
                attempt,
                "dead",
                None,
                None,
                Some("webhook endpoint was deleted"),
                None,
                Some(&now),
            )
            .await;
        };

        let secret = decrypt_secret(&self.config.master_key, &webhook.secret_encrypted)
            .map_err(AppError::Internal)?;

        let (client, parsed_url) = match build_ssrf_safe_client(
            &webhook.url,
            self.config.allow_local_webhooks,
        )
        .await
        {
            Ok(pair) => pair,
            Err(reason) => {
                return self
                    .record_failure(delivery, attempt, None, None, &reason)
                    .await;
            }
        };

        let timestamp = Utc::now().timestamp();
        let signature = sign_webhook_payload(&secret, timestamp, &delivery.payload_json);

        let resp_res = client
            .post(parsed_url)
            .header("Content-Type", "application/json")
            .header("X-ScruplePay-Event", &delivery.event_type)
            .header("X-ScruplePay-Delivery", &delivery.id)
            .header("X-ScruplePay-Timestamp", timestamp.to_string())
            .header("X-ScruplePay-Sig", signature)
            .body(delivery.payload_json.clone())
            .send()
            .await;

        match resp_res {
            Ok(mut resp) => {
                let status_code = resp.status();
                let mut body_bytes = Vec::new();
                while body_bytes.len() < MAX_RESPONSE_SNIPPET_BYTES {
                    match resp.chunk().await {
                        Ok(Some(chunk)) => {
                            let remaining = MAX_RESPONSE_SNIPPET_BYTES - body_bytes.len();
                            let take = chunk.len().min(remaining);
                            body_bytes.extend_from_slice(&chunk[..take]);
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
                let snippet = truncate_utf8_snippet(&body_bytes, MAX_RESPONSE_SNIPPET_BYTES);

                if status_code.is_success() {
                    let now = repo::now_rfc3339();
                    repo::update_webhook_delivery_result(
                        &self.db,
                        &delivery.id,
                        attempt,
                        "succeeded",
                        Some(i64::from(status_code.as_u16())),
                        Some(&snippet),
                        None,
                        None,
                        Some(&now),
                    )
                    .await
                } else {
                    let err_msg = format!("HTTP {}", status_code.as_u16());
                    self.record_failure(
                        delivery,
                        attempt,
                        Some(i64::from(status_code.as_u16())),
                        Some(&snippet),
                        &err_msg,
                    )
                    .await
                }
            }
            Err(err) => {
                let err_msg = format!("request failed: {err}");
                self.record_failure(delivery, attempt, None, None, &err_msg)
                    .await
            }
        }
    }

    async fn record_failure(
        &self,
        delivery: &WebhookDeliveryRow,
        attempt: i64,
        http_status: Option<i64>,
        response_snippet: Option<&str>,
        error_message: &str,
    ) -> AppResult<WebhookDeliveryRow> {
        let now_dt = Utc::now();
        if attempt >= delivery.max_attempts {
            let now_str = repo::format_rfc3339(now_dt);
            repo::update_webhook_delivery_result(
                &self.db,
                &delivery.id,
                attempt,
                "dead",
                http_status,
                response_snippet,
                Some(error_message),
                None,
                Some(&now_str),
            )
            .await
        } else {
            let backoff_idx = ((attempt - 1) as usize).min(RETRY_BACKOFF_SECS.len() - 1);
            let delay_secs = RETRY_BACKOFF_SECS[backoff_idx];
            let next_retry = repo::format_rfc3339(now_dt + ChronoDuration::seconds(delay_secs));
            repo::update_webhook_delivery_result(
                &self.db,
                &delivery.id,
                attempt,
                "failed",
                http_status,
                response_snippet,
                Some(error_message),
                Some(&next_retry),
                None,
            )
            .await
        }
    }

    /// Process one batch of due pending/failed webhook deliveries. Useful both for the background
    /// loop and deterministic integration tests.
    pub async fn process_due_once(&self) -> AppResult<usize> {
        let due = repo::list_due_webhook_deliveries(&self.db, 25).await?;
        let count = due.len();
        for delivery in due {
            if let Err(err) = self.deliver_once(&delivery).await {
                tracing::warn!(
                    delivery_id = %delivery.id,
                    error = %err,
                    "webhook delivery attempt encountered internal error"
                );
            }
        }
        Ok(count)
    }

    /// Run background webhook delivery polling loop until shutdown signal.
    pub async fn run_loop(self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        let interval = Duration::from_millis(self.config.webhook_poll_interval_ms.max(250));
        loop {
            if let Err(err) = self.process_due_once().await {
                tracing::error!(error = %err, "webhook worker poll failed");
            }
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    }
}

fn truncate_utf8_snippet(bytes: &[u8], max_bytes: usize) -> String {
    let slice = if bytes.len() > max_bytes {
        &bytes[..max_bytes]
    } else {
        bytes
    };
    String::from_utf8_lossy(slice).into_owned()
}
