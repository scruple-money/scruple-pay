pub const SCOPE_STORE_READ: &str = "store:read";
pub const SCOPE_INVOICES_READ: &str = "invoices:read";
pub const SCOPE_INVOICES_WRITE: &str = "invoices:write";
pub const SCOPE_WEBHOOKS_MANAGE: &str = "webhooks:manage";
pub const SCOPE_MCP_ACCESS: &str = "mcp:access";

pub const ALL_SCOPES: &[&str] = &[
    SCOPE_STORE_READ,
    SCOPE_INVOICES_READ,
    SCOPE_INVOICES_WRITE,
    SCOPE_WEBHOOKS_MANAGE,
    SCOPE_MCP_ACCESS,
];

pub fn validate_scopes(scopes: &[String]) -> Result<Vec<String>, String> {
    if scopes.is_empty() {
        return Err("at least one API key scope is required".to_string());
    }
    let mut normalized = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let s = scope.trim();
        if !ALL_SCOPES.contains(&s) {
            return Err(format!(
                "unknown scope {s:?}; valid scopes are: {}",
                ALL_SCOPES.join(", ")
            ));
        }
        if !normalized.iter().any(|existing: &String| existing == s) {
            normalized.push(s.to_string());
        }
    }
    Ok(normalized)
}

pub fn has_scope(scopes: &[String], required: &str) -> bool {
    scopes.iter().any(|s| s == required)
}
