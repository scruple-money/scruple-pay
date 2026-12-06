<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime } from '../lib/format';
  import { toast } from '../lib/toast.svelte';
  import type { GlobalRole, User } from '../lib/types';
  import Modal from '../components/Modal.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let users = $state<User[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Create user modal
  let createOpen = $state(false);
  let name = $state('');
  let email = $state('');
  let password = $state('');
  let role = $state<GlobalRole>('user');
  let creating = $state(false);
  let createError = $state<string | null>(null);

  async function loadUsers() {
    loading = true;
    error = null;
    try {
      users = await api.listUsers();
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load users.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (auth.isAdmin) {
      void loadUsers();
    }
  });

  function openCreate() {
    name = '';
    email = '';
    password = '';
    role = 'user';
    createError = null;
    createOpen = true;
  }

  async function handleCreate(e: SubmitEvent) {
    e.preventDefault();
    createError = null;
    if (password.length < 12) {
      createError = 'Password must be at least 12 characters.';
      return;
    }
    creating = true;
    try {
      await api.createUser({
        name: name.trim(),
        email: email.trim(),
        password,
        role,
      });
      createOpen = false;
      toast.success('User created.');
      await loadUsers();
    } catch (err) {
      createError = err instanceof ApiError ? err.message : 'Failed to create user.';
    } finally {
      creating = false;
    }
  }

  async function handleToggleActive(u: User) {
    try {
      await api.updateUser(u.id, { is_active: !u.is_active });
      toast.success(`${u.email} ${u.is_active ? 'disabled' : 're-enabled'}.`);
      await loadUsers();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to update user status.');
    }
  }

  async function handleRoleChange(u: User, nextRole: GlobalRole) {
    if (u.role === nextRole) return;
    try {
      await api.updateUser(u.id, { role: nextRole });
      toast.success(`Updated ${u.email} role to ${nextRole}.`);
      await loadUsers();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to update user role.');
      await loadUsers();
    }
  }

  async function handleDelete(u: User) {
    if (!window.confirm(`Permanently delete user ${u.email}?`)) return;
    try {
      await api.deleteUser(u.id);
      toast.success(`Deleted ${u.email}.`);
      await loadUsers();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to delete user.');
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Users</h1>
      <p class="page-subtitle">Manage ScruplePay accounts and global administrator privileges.</p>
    </div>
    {#if auth.isAdmin}
      <button type="button" class="btn btn-primary" onclick={openCreate}>
        + Create User
      </button>
    {/if}
  </div>

  {#if !auth.isAdmin}
    <div class="alert alert-warning">Only global administrators can manage user accounts.</div>
  {:else if error}
    <div class="alert alert-danger">{error}</div>
  {:else}
    <div class="card">
      {#if loading && users.length === 0}
        <div class="card-body row" style="justify-content: center; padding: 48px;">
          <span class="spinner"></span>
          <span class="muted">Loading users…</span>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>User</th>
                <th>Global Role</th>
                <th>Status</th>
                <th>Created</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each users as u (u.id)}
                {@const isSelf = auth.user?.id === u.id}
                <tr>
                  <td>
                    <div class="row" style="gap: 6px;">
                      <strong style="font-weight: 500;">{u.name}</strong>
                      {#if isSelf}
                        <span class="badge badge-accent">You</span>
                      {/if}
                    </div>
                    <div class="text-xs muted">{u.email}</div>
                  </td>
                  <td>
                    <select
                      class="select"
                      style="width: 120px; height: 30px; font-size: 12.5px;"
                      value={u.role}
                      disabled={isSelf}
                      aria-label={`Role for ${u.email}`}
                      onchange={(e) => handleRoleChange(u, (e.currentTarget as HTMLSelectElement).value as GlobalRole)}
                    >
                      <option value="user">User</option>
                      <option value="admin">Admin</option>
                    </select>
                  </td>
                  <td>
                    <StatusBadge status={u.is_active ? 'active' : 'disabled'} />
                  </td>
                  <td class="text-xs muted">{formatDateTime(u.created_at)}</td>
                  <td style="text-align: right;">
                    <div class="row" style="justify-content: flex-end; gap: 6px;">
                      <button
                        type="button"
                        class="btn btn-xs"
                        disabled={isSelf}
                        onclick={() => handleToggleActive(u)}
                      >
                        {u.is_active ? 'Disable' : 'Enable'}
                      </button>
                      <button
                        type="button"
                        class="btn btn-danger-outline btn-xs"
                        disabled={isSelf}
                        onclick={() => handleDelete(u)}
                      >
                        Delete
                      </button>
                    </div>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  {/if}
</div>

<Modal
  open={createOpen}
  title="Create User"
  subtitle="New users can be added to specific stores as owner, manager, or viewer."
  onclose={() => { createOpen = false; }}
>
  <form class="stack" onsubmit={handleCreate}>
    {#if createError}
      <div class="alert alert-danger">{createError}</div>
    {/if}

    <div class="field">
      <label for="u-name">Full Name</label>
      <input id="u-name" class="input" type="text" bind:value={name} required />
    </div>

    <div class="field">
      <label for="u-email">Email</label>
      <input id="u-email" class="input" type="email" bind:value={email} required />
    </div>

    <div class="field">
      <label for="u-password">Initial Password</label>
      <input
        id="u-password"
        class="input"
        type="password"
        bind:value={password}
        minlength={12}
        placeholder="Minimum 12 characters"
        required
      />
    </div>

    <div class="field">
      <label for="u-role">Global Role</label>
      <select id="u-role" class="select" bind:value={role}>
        <option value="user">User (store-scoped access)</option>
        <option value="admin">Admin (full server &amp; node access)</option>
      </select>
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 6px;">
      <button type="button" class="btn" onclick={() => { createOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={creating}>
        {creating ? 'Creating…' : 'Create User'}
      </button>
    </div>
  </form>
</Modal>
