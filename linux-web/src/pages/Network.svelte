<script lang="ts">
  import { onMount } from 'svelte'
  import { request } from '../lib/api'
  import type { SharedDiscovery } from '../lib/shared'
  let { discovery, allowWrites }: { discovery: SharedDiscovery; allowWrites: boolean } = $props()
  type Machine = {id: string; name: string; mac: string; broadcast: string; port: number; notes: string}
  type MachineStatus = {id: string; ip?: string; status: string}
  type AdGuard = {enabled: boolean; api_endpoint: string; launch_url: string; username: string; lan_ip: string}
  type AdStatus = {enabled: boolean; protection_enabled: boolean; filtering_enabled: boolean; protection_remaining_seconds?: number; filtering_remaining_seconds?: number}
  type WireGuard = {interface: string; is_running: boolean; writable: boolean; peers_writable: boolean; reason: string}
  type Rewrite = {domain: string; answer: string}
  const tabs = [{id: 'wol', label: 'Wake-on-LAN'}, {id: 'adguard', label: 'AdGuard Home'}, {id: 'wireguard', label: 'WireGuard'}]
  const availableTabs = $derived(tabs.filter(t => discovery.modules.some(m => m.id === t.id && m.availability !== 'unsupported')))
  let section = $state('wol')
  let machines = $state<Machine[]>([])
  let machineStatus = $state<MachineStatus[]>([])
  const emptyMachine = () => ({id: '', name: '', mac: '', broadcast: '255.255.255.255', port: 9, notes: ''})
  let machine = $state<Machine>(emptyMachine())
  let ad = $state<AdGuard | null>(null)
  let adStatus = $state<AdStatus | null>(null)
  let password = $state('')
  let rewrites = $state<Rewrite[]>([])
  let rewriteDraft = $state<Rewrite[] | null>(null)
  let rewriteLoading = $state(false)
  let rewriteController: AbortController | undefined
  let draftSort = $state<'domain'|'answer'>('domain')
  let draftDirection = $state(1)
  function sortDraft(key:typeof draftSort) {
    if(!rewriteDraft)return
    if(draftSort===key)draftDirection*=-1;else{draftSort=key;draftDirection=1}
    rewriteDraft=[...rewriteDraft].sort((a,b)=>draftDirection*a[key].localeCompare(b[key],undefined,{numeric:true,sensitivity:'base'}))
  }
  async function openRewrites() {
    if(!allowWrites||busy||rewriteLoading||!ad?.enabled)return
    rewriteController?.abort();const active=new AbortController();rewriteController=active;rewriteLoading=true;delete errors['DNS rewrite editor']
    try{const fresh=await request<Rewrite[]>('/api/shared/adguard/rewrites',{signal:active.signal});if(!active.signal.aborted&&section==='adguard'){rewrites=fresh;rewriteDraft=fresh.map(r=>({...r}));draftSort='domain';draftDirection=1;rewriteDraft.sort((a,b)=>a.domain.localeCompare(b.domain,undefined,{numeric:true,sensitivity:'base'}))}}
    catch(e){if(!active.signal.aborted)errors['DNS rewrite editor']=String(e)}
    finally{if(!active.signal.aborted)rewriteLoading=false}
  }
  let rewriteSort = $state<'domain'|'answer'>('domain')
  let rewriteDirection = $state(1)
  function sortRewrites(key: typeof rewriteSort) { if (rewriteSort===key) rewriteDirection *= -1; else {rewriteSort=key; rewriteDirection=1} }
  const sortedRewrites = $derived(rewrites.map((rewrite,index)=>({rewrite,index})).sort((a,b)=>rewriteDirection*a.rewrite[rewriteSort].localeCompare(b.rewrite[rewriteSort],undefined,{numeric:true})))
  let notesDialog = $state<HTMLDialogElement>()
  let notesMachine = $state<Machine | null>(null)
  function showNotes(item:Machine) {notesMachine=item;notesDialog?.showModal()}
  let pollError = $state('')
  let pollController: AbortController | undefined
  let polling = false
  const pauseMinutes = [1, 10, 30, 60]
  function remaining(seconds?: number) { return seconds == null ? 'Indefinite' : Math.floor(seconds / 60) + 'm ' + (seconds % 60) + 's' }
  function launchAdGuard() {
    try { const url = new URL(ad?.launch_url || ad?.api_endpoint || ''); if (!['http:', 'https:'].includes(url.protocol)) throw new Error('Invalid launch URL'); window.open(url.href, '_blank', 'noopener,noreferrer') }
    catch { errors['Launch'] = 'Configure a valid HTTP or HTTPS launch URL.' }
  }
  async function pollStatus() {
    if (loading || busy || polling || (section !== 'wol' && section !== 'adguard') || (section === 'adguard' && !ad?.enabled)) return
    const current = section; const active = new AbortController(); pollController = active; polling = true
    try {
      if (current === 'wol') { const value = await request<MachineStatus[]>('/api/shared/wol/status', {signal: active.signal}); if (!active.signal.aborted && section === current && !busy && !loading) machineStatus = value }
      else { const value = await request<AdStatus>('/api/shared/adguard/status', {signal: active.signal}); if (!active.signal.aborted && section === current && !busy && !loading) adStatus = value }
      if (!active.signal.aborted) pollError = ''
    } catch (e) { if (!active.signal.aborted) pollError = String(e) }
    finally { polling = false }
  }
  type Peer = {public_key: string; allowed_ips: string; endpoint: string | null; persistent_keepalive: number | null}
  type PeerConfig = {revision: string; peers: Peer[]; address: string; listen_port: number | null; is_running: boolean}
  let wg = $state<WireGuard | null>(null)
  let peerConfig = $state<PeerConfig | null>(null)
  let peerDraft = $state<Peer[] | null>(null)
  let peerRevision = $state('')
  function openPeerBatch(){if(!canEditPeers||!peerConfig)return;peerDraft=peerConfig.peers.map(p=>({...p}));peerRevision=peerConfig.revision;resetPeer()}
  async function savePeerBatch(){
    if(!canEditPeers||!peerDraft||!peerConfig)return
    if(peerRevision!==peerConfig.revision){errors['Peers']='Peer configuration changed; cancel and reopen the editor before saving.';return}
    const peers=peerDraft.map(p=>({...p,public_key:p.public_key.trim(),allowed_ips:p.allowed_ips.trim(),endpoint:p.endpoint?.trim()||null,persistent_keepalive:p.persistent_keepalive??null}))
    if(await mutate('wireguard/peers','PUT',{revision:peerRevision,peers})){peerDraft=null;peerRevision=''}
  }
  const emptyPeer = (): Peer => ({public_key: '', allowed_ips: '', endpoint: null, persistent_keepalive: null})
  let peer = $state<Peer>(emptyPeer())
  let editingPeer = $state('')
  let endpoint = $state('')
  let keepalive = $state<number | undefined>(undefined)
  function editPeer(value: Peer) { editingPeer = value.public_key; peer = {...value}; endpoint = value.endpoint || ''; keepalive = value.persistent_keepalive ?? undefined }
  function resetPeer() { editingPeer = ''; peer = emptyPeer(); endpoint = ''; keepalive = undefined }
  async function savePeers(peers: Peer[]) {
    if (!canEditPeers || !peerConfig || peerDraft) return
    if (await mutate('wireguard/peers', 'PUT', {revision: peerConfig.revision, peers})) resetPeer()
  }
  async function savePeer() {
    if (!peerConfig) return
    const next = {...peer, endpoint: endpoint.trim() || null, persistent_keepalive: keepalive ?? null}
    await savePeers(editingPeer ? peerConfig.peers.map(p => p.public_key === editingPeer ? next : p) : [...peerConfig.peers, next])
  }
  let errors = $state<Record<string,string>>({})
  let busy = $state(false)
  let loading = $state(false)
  const canEditPeers = $derived(allowWrites && !!wg?.peers_writable && !wg.is_running && !!peerConfig && !peerConfig.is_running && !loading && !busy)
  let message = $state('')
  let controller: AbortController | undefined
  async function refresh() {
    pollController?.abort(); controller?.abort(); const active = new AbortController(); controller = active
    errors = {}; loading = true
    async function read<T>(key: string, path: string, apply: (value: T) => void) {
      try { const data = await request<T>('/api/shared/' + path, {signal: active.signal}); if (!active.signal.aborted) apply(data) }
      catch (failure) { if (!active.signal.aborted) errors[key] = failure instanceof Error ? failure.message : String(failure) }
    }
    if (section === 'wol') await Promise.all([
      read<Machine[]>('Machines', 'wol', v => machines = v),
      read<MachineStatus[]>('Reachability', 'wol/status', v => machineStatus = v)
    ])
    else if (section === 'adguard') {
      adStatus = null; rewrites = []
      await read<AdGuard>('Configuration', 'adguard/config', v => ad = v)
      if (ad?.enabled && !active.signal.aborted) await Promise.all([
        read<AdStatus>('Status', 'adguard/status', v => adStatus = v),
        read<Rewrite[]>('DNS rewrites', 'adguard/rewrites', v => rewrites = v)
      ])
    } else {
      peerConfig = null
      await read<WireGuard>('WireGuard', 'wireguard/status', v => wg = v)
      if (wg?.peers_writable && !active.signal.aborted) await read<PeerConfig>('Peers', 'wireguard/peers', v => peerConfig = v)
    }
    if (!active.signal.aborted) loading = false
  }
  async function mutate(path: string, method: string, body?: unknown, timeout = 60_000): Promise<boolean> {
    if (!allowWrites || busy) return false
    busy = true; errors = {}; message = ''
    try {
      pollController?.abort()
      const result = await request<{message?: string; machine?: string; packets_sent?: number; simulated?: boolean}>('/api/shared/' + path, {method, body: body === undefined ? undefined : JSON.stringify(body)}, timeout)
      message = result.packets_sent !== undefined ? `${result.simulated ? 'Simulated' : 'Sent'} ${result.packets_sent} packets to ${result.machine}` : result.message || 'Operation completed'; await refresh(); return true
    } catch (failure) { errors['Operation'] = failure instanceof Error ? failure.message : String(failure); return false }
    finally { busy = false }
  }
  async function saveMachine() {
    const {id, ...body} = machine
    if (await mutate('wol' + (id ? '/' + encodeURIComponent(id) : ''), id ? 'PUT' : 'POST', body)) machine = emptyMachine()
  }
  async function saveAdGuard() {
    if (!ad) return
    try { await mutate('adguard/config', 'PUT', {...ad, ...(password ? {password} : {})}) }
    finally { password = '' }
  }
  async function saveRewrites() { if (rewriteDraft && await mutate('adguard/rewrites', 'PUT', rewriteDraft)) rewriteDraft = null }
  function switchTab(id: string) { if ((rewriteDraft || peerDraft) && !confirm('Discard unsaved edits?')) return; rewriteController?.abort();rewriteLoading=false;rewriteDraft = null;peerDraft=null;peerRevision=''; section = id; message = ''; password = ''; pollError = ''; void refresh() }
  onMount(() => { section = availableTabs[0]?.id || 'wol'; void refresh(); const timer = setInterval(pollStatus, 3000); return () => { clearInterval(timer); controller?.abort(); pollController?.abort(); rewriteController?.abort() } })
</script>

<div class="connection-tabs">
  {#each availableTabs as tab}<button class:active={section === tab.id} disabled={busy} onclick={() => switchTab(tab.id)}>{tab.label}</button>{/each}
  <button disabled={busy || loading || rewriteLoading} onclick={refresh}>{loading ? 'Refreshing…' : 'Refresh'}</button>
</div>
{#each Object.entries(errors) as [key, error]}<p class="error-inline" role="alert">{key}: {error}</p>{/each}
{#if message}<p class="status-inline" role="status">{message}</p>{/if}
{#if pollError}<p class="error-inline" role="alert">Status refresh: {pollError} (showing last known status)</p>{/if}
{#if section === 'wol'}
  <section class="panel"><div class="resource-heading"><h2>Wake-on-LAN machines</h2></div><p class="muted">Send magic packets from this server to machines on a reachable LAN.</p>
    <div class="shared-table"><table><thead><tr><th>Machine</th><th>MAC address</th><th>Reachability</th><th>Actions</th></tr></thead><tbody>
      {#each machines as item (item.id)}
        {@const reach = machineStatus.find(s => s.id === item.id)}
        <tr><td><strong>{item.name}</strong></td><td class="mono">{item.mac}</td><td>{reach?.status || 'unknown'} {reach?.ip || ''}</td><td>
          <div class="table-actions">
            <button disabled={!allowWrites || busy} onclick={() => mutate('wol/' + item.id + '/wake', 'POST')}>Wake</button>
            <button disabled={!allowWrites || busy} onclick={() => machine = {...item}}>Edit</button>
            <button type="button" onclick={()=>showNotes(item)}>Notes</button>
            <button class="danger-button" disabled={!allowWrites || busy} onclick={() => { if (confirm('Delete ' + item.name + '?')) void mutate('wol/' + item.id, 'DELETE') }}>Delete</button>
          </div>
        </td></tr>
      {/each}
    </tbody></table></div>
    {#if !machines.length && !loading}<p class="muted resource-hint">No machines configured.</p>{/if}
    {#if allowWrites}<form class="subsection form-stack" onsubmit={e => { e.preventDefault(); void saveMachine() }}>
      <h3>{machine.id ? 'Edit machine' : 'Add machine'}</h3>
      <div class="form-grid">
        <div class="form-field"><label for="wol-name">Name</label><input id="wol-name" bind:value={machine.name} required /></div>
        <div class="form-field"><label for="wol-mac">MAC address</label><input id="wol-mac" bind:value={machine.mac} placeholder="aa:bb:cc:dd:ee:ff" required /></div>
        <div class="form-field"><label for="wol-broadcast">Broadcast address</label><input id="wol-broadcast" bind:value={machine.broadcast} required /></div>
        <div class="form-field"><label for="wol-port">UDP port</label><input id="wol-port" type="number" min="1" max="65535" bind:value={machine.port} required /></div>
      </div>
      <div class="form-field"><label for="wol-notes">Notes</label><textarea id="wol-notes" bind:value={machine.notes} rows="3"></textarea></div>
      <div class="form-actions"><button class="primary" disabled={busy}>Save machine</button><button type="button" disabled={busy} onclick={() => machine = emptyMachine()}>Reset</button></div>
    </form>{/if}
  </section>
{:else if section === 'adguard'}
  <section class="panel"><div class="resource-heading"><h2>AdGuard Home connection</h2>{#if ad}<button class="small-button" type="button" onclick={launchAdGuard}>Launch Web UI</button>{/if}</div><p class="muted">Connect to an existing AdGuard Home instance; Maestro does not install the daemon.</p>
    {#if ad}<form class="subsection" onsubmit={e => { e.preventDefault(); void saveAdGuard() }}>
      <fieldset class="bare form-stack" disabled={!allowWrites || busy}>
        <label class="checkbox-row"><input type="checkbox" bind:checked={ad.enabled} /> Enable integration</label>
        <div class="form-grid">
          <div class="form-field"><label for="ag-endpoint">API endpoint</label><input id="ag-endpoint" type="url" bind:value={ad.api_endpoint} placeholder="http://127.0.0.1:3000" required={ad.enabled} /></div>
          <div class="form-field"><label for="ag-launch">Launch URL</label><input id="ag-launch" type="url" bind:value={ad.launch_url} /></div>
          <div class="form-field"><label for="ag-user">Username</label><input id="ag-user" bind:value={ad.username} /></div>
          <div class="form-field"><label for="ag-pass">Password (leave blank to retain)</label><input id="ag-pass" type="password" autocomplete="new-password" bind:value={password} /></div>
          <div class="form-field"><label for="ag-ip">LAN IP</label><input id="ag-ip" bind:value={ad.lan_ip} /></div>
        </div>
        <div class="form-actions"><button class="primary">Save connection</button></div>
      </fieldset>
    </form>{/if}
  </section>
  {#if adStatus?.enabled}<section class="panel"><div class="resource-heading"><h2>Protection and filtering</h2></div>
    <div class="form-grid">
    {#each ['protection', 'filtering'] as kind}
      {@const enabled = kind === 'protection' ? adStatus.protection_enabled : adStatus.filtering_enabled}
      {@const seconds = kind === 'protection' ? adStatus.protection_remaining_seconds : adStatus.filtering_remaining_seconds}
      <div class="subsection" style="margin-top:0;padding-top:0;border-top:0">
        <h3>DNS {kind}</h3>
        <p class="muted">{enabled ? 'Enabled' : seconds != null && seconds > 0 ? 'Paused · ' + remaining(seconds) : 'Disabled'}</p>
        <div class="panel-actions panel-actions-top">
          {#if enabled}
            {#each pauseMinutes as duration}
              <button class="small-button" disabled={!allowWrites || busy} onclick={() => mutate('adguard/' + kind, 'POST', {enabled: false, duration_minutes: duration})}>{duration} min</button>
            {/each}
          {:else}<button class="primary small-button" disabled={!allowWrites || busy} onclick={() => mutate('adguard/' + kind, 'POST', {enabled: true})}>Resume</button>{/if}
        </div>
      </div>
    {/each}
    </div>
  </section>{/if}
  {#if ad?.enabled && !errors['DNS rewrites'] && !loading}<section class="panel"><div class="resource-heading"><h2>DNS rewrites</h2><span class="muted">{rewrites.length} editable</span></div><p class="muted">Nginx-managed names are excluded.</p>
    <div class="shared-table"><table><thead><tr>{#each ['domain','answer'] as key}<th aria-sort={rewriteSort===key?(rewriteDirection===1?'ascending':'descending'):'none'}><button class="table-sort" type="button" onclick={()=>sortRewrites(key as typeof rewriteSort)}>{key==='domain'?'Domain':'Answer'} {rewriteSort===key?(rewriteDirection===1?'↑':'↓'):'↕'}</button></th>{/each}<th>Action</th></tr></thead><tbody>
      {#each sortedRewrites as {rewrite,index}}<tr><td>{rewrite.domain}</td><td>{rewrite.answer}</td><td><div class="table-actions"><button class="danger-button" disabled={!allowWrites || busy || !!rewriteDraft || rewriteLoading} onclick={() => { if (confirm('Remove this DNS rewrite?')) void mutate('adguard/rewrites', 'PUT', rewrites.filter((_, i) => i !== index)) }}>Remove</button></div></td></tr>{/each}
    </tbody></table></div>
    {#if allowWrites}
      {#if rewriteDraft}
        <form class="subsection" onsubmit={e => { e.preventDefault(); void saveRewrites() }}><fieldset class="bare form-stack" disabled={busy}>
          <div class="shared-table"><table><thead><tr>{#each ['domain','answer'] as key}<th aria-sort={draftSort===key?(draftDirection===1?'ascending':'descending'):'none'}><button class="table-sort" type="button" onclick={()=>sortDraft(key as typeof draftSort)}>Sort {key} {draftSort===key?(draftDirection===1?'↑':'↓'):'↕'}</button></th>{/each}<th>Action</th></tr></thead><tbody>
          {#each rewriteDraft as rewrite, index}
            <tr><td><label class="sr-only" for={'rw-dom-'+index}>Domain</label><input id={'rw-dom-'+index} bind:value={rewrite.domain} required /></td><td><label class="sr-only" for={'rw-ans-'+index}>Answer</label><input id={'rw-ans-'+index} bind:value={rewrite.answer} required /></td><td><div class="table-actions"><button class="danger-button" type="button" disabled={busy} onclick={() => { if (rewriteDraft) rewriteDraft = rewriteDraft.filter((_, i) => i !== index) }}>Delete</button></div></td></tr>
          {/each}</tbody></table></div>
          <div class="form-actions"><button type="button" disabled={busy} onclick={() => { if (rewriteDraft) rewriteDraft = [...rewriteDraft, {domain: '', answer: ''}] }}>Add rewrite</button><button class="primary" disabled={busy}>Save rewrites</button><button type="button" disabled={busy} onclick={() => rewriteDraft = null}>Cancel</button></div></fieldset>
        </form>
      {:else}<div class="form-actions"><button disabled={busy || rewriteLoading || !ad.enabled} onclick={openRewrites}>{rewriteLoading?'Loading rewrites…':'Manage DNS rewrites'}</button></div>{/if}
    {/if}
  </section>{/if}
{:else}
  <section class="panel"><div class="resource-heading"><h2>WireGuard</h2>{#if wg}<span class="project-state" class:running={wg.is_running}>{wg.is_running ? 'Present' : 'Not present'}</span>{/if}</div><p class="muted">Manage the native wg-quick@wg0.service using the optional restricted admin helper. Peer editing requires the separate wireguard_peers grant. Interface private keys, hooks and addresses remain administrator-owned.</p>
    {#if wg}<p><strong>{wg.interface}</strong> · {wg.reason}</p>
      <div class="panel-actions panel-actions-top">
        <button class="primary" disabled={!allowWrites || busy || !wg.writable || wg.is_running || !!peerDraft} onclick={() => mutate('wireguard/toggle', 'POST', {enable: true}, 1_600_000)}>Start</button>
        <button class="danger-button" disabled={!allowWrites || busy || !wg.writable || !wg.is_running} onclick={() => { if (confirm('Stop WireGuard? This may disconnect remote clients.')) void mutate('wireguard/toggle', 'POST', {enable: false}, 1_600_000) }}>Stop</button>
      </div>
    {:else if !loading}<p class="muted resource-hint">Status unavailable.</p>{/if}
  </section>
  {#if peerConfig}
    <section class="panel"><div class="resource-heading"><h2>WireGuard peers</h2></div>
      <p class="muted">Interface address: {peerConfig.address || '—'} · Listen port: {peerConfig.listen_port ?? '—'}</p>
      <p class="policy-note" style="margin-top:12px">Stop the interface before editing peers, then start it again so wg-quick applies routes. Existing preshared keys are retained when the public key is unchanged. Private keys are never returned.</p>
      <div class="shared-table"><table><thead><tr><th>Public key</th><th>Allowed IPs</th><th>Endpoint</th><th>Keepalive</th><th>Actions</th></tr></thead><tbody>
        {#each peerConfig.peers as item (item.public_key)}
          <tr><td class="mono">{item.public_key}</td><td>{item.allowed_ips}</td><td>{item.endpoint || '—'}</td><td>{item.persistent_keepalive ?? '—'}</td><td>
            <div class="table-actions">
              <button disabled={!canEditPeers || !!peerDraft} onclick={() => editPeer(item)}>Edit</button>
              <button class="danger-button" disabled={!canEditPeers || !!peerDraft} onclick={() => { if (peerConfig && confirm('Remove this WireGuard peer?')) void savePeers(peerConfig.peers.filter(p => p.public_key !== item.public_key)) }}>Remove</button>
            </div>
          </td></tr>
        {/each}
      </tbody></table></div>
      {#if allowWrites}<div class="panel-actions panel-actions-top"><button disabled={!canEditPeers || !!peerDraft} onclick={openPeerBatch}>Manage peers</button></div>
      {#if peerDraft}<form class="subsection form-stack" onsubmit={e=>{e.preventDefault();void savePeerBatch()}}><fieldset class="bare form-stack" disabled={!canEditPeers}>
        <h3>Edit peer list</h3><p class="muted">Save all changes together. Existing preshared keys are retained only for unchanged public keys.</p>
        {#each peerDraft as item,index}<div class="form-grid" style="align-items:end"><div class="form-field"><label for={'bp-pk-'+index}>Batch public key</label><input id={'bp-pk-'+index} bind:value={item.public_key} required /></div><div class="form-field"><label for={'bp-ip-'+index}>Batch allowed IP networks</label><input id={'bp-ip-'+index} bind:value={item.allowed_ips} required /></div><div class="form-field"><label for={'bp-ep-'+index}>Batch endpoint</label><input id={'bp-ep-'+index} value={item.endpoint??''} oninput={e=>item.endpoint=e.currentTarget.value||null}/></div><div class="form-field"><label for={'bp-ka-'+index}>Batch keepalive</label><input id={'bp-ka-'+index} type="number" min="0" max="65535" value={item.persistent_keepalive??''} oninput={e=>item.persistent_keepalive=e.currentTarget.value===''?null:Number(e.currentTarget.value)}/></div><div><button class="danger-button small-button" type="button" onclick={()=>{if(peerDraft)peerDraft=peerDraft.filter((_,i)=>i!==index)}}>Remove draft peer</button></div></div>{/each}
        <div class="form-actions"><button type="button" onclick={()=>{if(peerDraft)peerDraft=[...peerDraft,emptyPeer()]}}>Add draft peer</button><button class="primary" type="submit">Save peers</button><button type="button" disabled={busy} onclick={()=>{peerDraft=null;peerRevision=''}}>Cancel peer edits</button></div></fieldset></form>
      {:else}<form class="subsection" onsubmit={event => { event.preventDefault(); void savePeer() }}>
        <fieldset class="bare form-stack" disabled={!canEditPeers}>
          <h3>{editingPeer ? 'Edit peer' : 'Add peer'}</h3>
          <div class="form-grid">
            <div class="form-field"><label for="wg-pk">Public key</label><input id="wg-pk" bind:value={peer.public_key} required disabled={!!editingPeer} /></div>
            <div class="form-field"><label for="wg-ips">Allowed IP networks (comma separated)</label><input id="wg-ips" bind:value={peer.allowed_ips} required /></div>
            <div class="form-field"><label for="wg-ep">Endpoint (optional)</label><input id="wg-ep" value={endpoint} oninput={e=>endpoint=e.currentTarget.value} placeholder="vpn.example.net:51820" /></div>
            <div class="form-field"><label for="wg-ka">Persistent keepalive (seconds)</label><input id="wg-ka" type="number" min="0" max="65535" bind:value={keepalive} /></div>
          </div>
          <div class="form-actions"><button class="primary">Save peer</button><button type="button" onclick={resetPeer}>Reset</button></div>
        </fieldset>
      </form>{/if}{/if}
    </section>
  {:else if wg && !wg.peers_writable}<p class="policy-note">To enable peer management, authorize wireguard_peers in the root-owned helper policy.</p>{/if}
  {#if peerDraft && !peerConfig}<p class="error-inline">The peer configuration is currently unavailable. Refresh to verify permission and revision before saving.</p><div class="panel-actions"><button disabled={busy} onclick={()=>{peerDraft=null;peerRevision=''}}>Cancel peer edits</button></div>{/if}
{/if}

<dialog bind:this={notesDialog} class="modal-dialog" aria-label="Machine notes" onclick={event => { if (event.target === notesDialog) notesDialog?.close() }}>
  <div class="modal-header">
    <div><div class="eyebrow">MACHINE NOTES</div><h2>{notesMachine?.name}</h2></div>
    <button class="small-button" type="button" onclick={()=>notesDialog?.close()}>Close</button>
  </div>
  <div class="modal-body">
    <p style="white-space:pre-wrap;overflow-wrap:anywhere">{notesMachine?.notes || 'No notes'}</p>
  </div>
  <div class="modal-footer">
    <button type="button" onclick={()=>notesDialog?.close()}>Close notes</button>
  </div>
</dialog>
