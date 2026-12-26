<script lang="ts">
  import { onMount } from 'svelte'
  import ConfirmDialog from '../lib/ConfirmDialog.svelte'
  import { invokeTool, request, startJob, type Discovery, type Job } from '../lib/api'

  let { discovery, nginxReady, allowWrites, onRefresh }: {
    discovery: Discovery
    nginxReady: boolean
    allowWrites: boolean
    onRefresh: () => Promise<void>
  } = $props()

  const dependencies = [
    { id: 'podman', name: 'Podman', description: 'Rootless containers with Quadlet or Podman Compose.' },
    { id: 'docker', name: 'Docker', description: 'Containers and projects with Docker Compose.' },
    { id: 'incus', name: 'Incus', description: 'Virtual machines and system containers.' },
    { id: 'virtualization', name: 'QEMU / libvirt', description: 'KVM virtual machines. The package group targets x86.' },
    { id: 'samba', name: 'Samba', description: 'SMB file shares and Windows network discovery.' },
    { id: 'nfs', name: 'NFS', description: 'Network File System exports.' },
    { id: 'nginx', name: 'Nginx', description: 'Web sites and reverse proxies.' },
    { id: 'dehydrated', name: 'Dehydrated', description: 'ACME client for certificate issuance and renewal.' },
  ] as const
  type Dependency = (typeof dependencies)[number]
  type ShareProtocol = 'samba' | 'nfs'
  type Operation =
    | { kind: 'install'; dependency: Dependency }
    | { kind: 'setup'; protocol: ShareProtocol; name: string }
    | { kind: 'packages'; names: string }

  let pending = $state<Operation | null>(null)
  let activeJob = $state<string | null>(null)
  let submitting = $state(false)
  let checking = $state(false)
  let error = $state('')
  let feedback = $state('')
  let packageNames = $state('')
  let changeNotify = $state(true)
  let dehydratedLocked = $state(true)
  let shareServers = $state<{ protocol: string; setupRequired: boolean; discoveryAvailable?: boolean }[]>([])
  let controller: AbortController | undefined
  const canInstall = $derived(discovery.permissions?.packageWrites.status === 'ready')
  const canSetup = $derived(canInstall && discovery.permissions?.shareWrites?.status === 'ready')
  const busy = $derived(submitting || activeJob !== null)
  const installed = (id: Dependency['id']) => discovery.dependencies[id]
  const needsCompose = (id: Dependency['id']) =>
    (id === 'podman' && !discovery.dependencies.podmanCompose) ||
    (id === 'docker' && !discovery.dependencies.dockerCompose)

  async function readSetupStatus(installedDependencies: Discovery['dependencies']) {
    controller?.abort()
    const current = new AbortController()
    controller = current
    const signal = current.signal
    const protocols = (['samba', 'nfs'] as const).filter(protocol => installedDependencies[protocol])
    const results = await Promise.allSettled([
      request<{ locked: boolean; status: string }>('/api/shared/certificates/lock', { signal }),
      protocols.length
        ? invokeTool<{ backends: typeof shareServers }>('shares_list', protocols.length === 1 ? { protocol: protocols[0] } : {}, signal)
        : Promise.resolve({ backends: [] }),
    ])
    if (signal.aborted) return
    const [lock, shares] = results
    dehydratedLocked = lock.status !== 'fulfilled' || lock.value.locked || lock.value.status === 'running'
    shareServers = shares.status === 'fulfilled' ? shares.value.backends : []
    if (lock.status === 'rejected' || shares.status === 'rejected') error = 'Could not read dependency setup status.'
  }

  async function refresh() {
    checking = true
    error = ''
    try { await onRefresh() }
    catch (failure) { error = failure instanceof Error ? failure.message : 'Could not refresh dependencies.' }
    finally { checking = false }
  }

  $effect(() => { void readSetupStatus(discovery.dependencies) })

  async function perform() {
    const operation = pending
    if (!operation || busy) return
    submitting = true
    error = ''
    feedback = ''
    try {
      if (operation.kind === 'install' && operation.dependency.id === 'dehydrated') {
        if (!allowWrites || dehydratedLocked) return
        await request('/api/shared/certificates/dehydrated/update', { method: 'POST' }, 60_000)
        await refresh()
        feedback = 'Dehydrated download completed.'
        return
      }
      if (!canInstall || (operation.kind === 'setup' && !canSetup)) return
      const job = operation.kind === 'setup'
        ? await startJob('shares_setup', { protocol: operation.protocol, changeNotify, confirm: true })
        : operation.kind === 'packages' || operation.dependency.id === 'nginx'
          ? await startJob('packages_install', { packages: operation.kind === 'packages' ? operation.names : 'nginx', confirm: true })
          : await startJob('dependencies_install', { target: operation.dependency.id, confirm: true })
      activeJob = job.id
      feedback = 'Operation started. Follow its progress in Activity.'
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'Could not complete dependency operation.'
    } finally {
      pending = null
      submitting = false
    }
  }

  onMount(() => {
    const finished = (event: Event) => {
      const job = (event as CustomEvent<Job>).detail
      if (job.id !== activeJob) return
      activeJob = null
      if (job.state === 'succeeded') feedback = 'Operation completed.'
      else {
        feedback = ''
        error = job.error || `Operation ${job.state}.`
      }
    }
    window.addEventListener('maestro:job-finished', finished)
    return () => { controller?.abort(); window.removeEventListener('maestro:job-finished', finished) }
  })
</script>

<div class="resource-heading">
  <h2>Optional software</h2>
  <button disabled={checking || busy} onclick={refresh}>{checking ? 'Checking…' : 'Check installed software'}</button>
</div>
{#if !canInstall && discovery.permissions?.packageWrites.reason}
  <p class="policy-note">{discovery.permissions.packageWrites.reason}</p>
{/if}
{#if error}<p class="error-inline" role="alert">{error}</p>{/if}
{#if feedback}<p class="job-feedback" role="status">{feedback}</p>{/if}

<div class="dependency-grid">
  {#each dependencies as dependency (dependency.id)}
    {@const id = dependency.id}
    {@const present = installed(id)}
    {@const server = shareServers.find(server => server.protocol === id)}
    <section class="panel dependency">
      <div class="resource-heading">
        <h3>{dependency.name}</h3>
        <span class="project-state" class:running={present}>{present ? 'Installed' : 'Not installed'}</span>
      </div>
      <p>{dependency.description}</p>
      {#if present && needsCompose(id)}<p class="muted">Compose is unavailable.</p>{/if}
      {#if id === 'podman' && present && !discovery.dependencies.podmanQuadlet}
        <p class="muted">Quadlet requires Podman’s systemd user generator and an owner-only containers/systemd/maestro directory under the workload account’s configuration directory. Restart Maestro after installing Podman.</p>
      {/if}
      {#if id === 'nginx' && present && !nginxReady}
        <p class="muted">Run <code>init-nginx</code> with your Linux Maestro configuration as the workload account. Restart Maestro if Nginx was just installed.</p>
      {/if}
      {#if server?.setupRequired}<p class="muted">Host server setup is required.</p>{/if}
      {#if id === 'samba' && present && server?.discoveryAvailable === false && canSetup}
        <p class="muted">Windows network discovery is unavailable.</p>
      {/if}
      <div class="panel-actions panel-actions-top">
        {#if id === 'dehydrated' || !present || needsCompose(id)}
          <button disabled={busy || checking || (id === 'dehydrated' ? !allowWrites || dehydratedLocked : !canInstall)}
            onclick={() => { pending = { kind: 'install', dependency } }}>
            {id === 'dehydrated' && present ? 'Update…' : needsCompose(id) && present ? 'Install Compose support…' : 'Install…'}
          </button>
        {/if}
        {#if (id === 'samba' || id === 'nfs') && present}
          <button disabled={busy || checking || !canSetup} onclick={() => { pending = { kind: 'setup', protocol: id, name: dependency.name } }}>Set up server…</button>
          {#if !canSetup && canInstall}<p class="muted">Server setup requires authorized share grants.</p>{/if}
        {/if}
      </div>
      {#if id === 'samba' && present && canSetup}
        <label class="checkbox-row change-notify"><input type="checkbox" bind:checked={changeNotify} /> Notify clients of filesystem changes for Samba shares</label>
      {/if}
    </section>
  {/each}
</div>

<form class="panel" onsubmit={(event) => { event.preventDefault(); if (packageNames.trim()) pending = { kind: 'packages', names: packageNames.trim() } }}>
  <div class="form-field">
    <label for="package-names">Install repository packages</label>
    <div class="panel-toolbar" style="margin-top:0">
      <div class="search-field" style="max-width:none"><input id="package-names" placeholder="Package names separated by spaces" bind:value={packageNames} disabled={!canInstall || busy} required maxlength={4096} /></div>
      <button class="primary" disabled={!canInstall || busy || !packageNames.trim()}>Install packages…</button>
    </div>
  </div>
</form>

<ConfirmDialog
  open={pending !== null}
  title={pending?.kind === 'setup' ? `Set up the ${pending.name} server` : pending?.kind === 'install' ? `Install or update ${pending.dependency.name}` : 'Install repository packages'}
  description={pending?.kind === 'setup'
    ? 'Install native server packages, prepare the managed configuration and enable and start the server. Shared data is preserved.'
    : pending?.kind === 'install' && pending.dependency.id === 'dehydrated'
      ? 'Download Dehydrated for Maestro’s local certificate service.'
      : `Install ${pending?.kind === 'packages' ? pending.names : 'the required packages'} from your configured repositories. Package scripts may start services. On Arch this also upgrades the system.`}
  label={pending?.kind === 'setup' ? 'Set up server' : pending?.kind === 'install' && pending.dependency.id === 'dehydrated' ? 'Download' : 'Install'}
  busy={submitting}
  onConfirm={perform}
  onClose={() => { pending = null }}
/>

<style>
  .dependency-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 260px), 1fr));
    gap: 16px;
    margin: 16px 0 20px;
  }
  .dependency { margin: 0; display: flex; flex-direction: column; }
  .dependency h3 { margin: 0; }
  .dependency .panel-actions-top { margin-top: auto; padding-top: 16px; }
  .change-notify { margin-top: 12px; }
</style>
