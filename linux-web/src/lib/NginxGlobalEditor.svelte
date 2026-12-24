<script lang="ts">
  import { untrack } from 'svelte'
  import NginxFields from './NginxFields.svelte'
  import NginxPolicyEditor from './NginxPolicyEditor.svelte'
  import { clone, lines, sharedFields, sharedGroups, listenerNames, type GlobalSettings, type Endpoint, type Usage, type Listener, type HttpAccess } from './nginx-config'
  let { initial, usage, section = 'policies', onSectionChange, disabled = false, saveError = '', onSave, onCancel }:
    {initial: GlobalSettings; usage: Usage; section?: 'policies'|'settings'; onSectionChange?: (section: 'policies'|'settings') => void; disabled?: boolean; saveError?: string; onSave: (value: GlobalSettings) => Promise<void>; onCancel: () => void} = $props()
  // Capture the saved configuration once per editor mount, without resetting
  // unsaved edits when the parent refreshes.
  const snapshot = untrack(() => clone(initial))
  let draft = $state<GlobalSettings>(clone(snapshot))
  let listenerName = $state('')
  let accessName = $state('')
  let limitName = $state('')
  let error = $state('')
  let pendingEdits = $state(false)
  let http = $state<HttpAccess>(clone(snapshot.http_access ?? {mode:'renewal_only',window_seconds:3600,listener_profile:'legacy',wan:null,externally_managed_wan:false}))
  let manageHttp = $state(snapshot.http_access !== undefined)
  let allowed = $state(snapshot.allowed_ips.join('\n'))
  let suffixes = $state(snapshot.free_subdomains.join('\n'))
  const validName = (name: string) => /^[A-Za-z0-9_]{1,32}$/.test(name)
  const used = (group: 'listener'|'access'|'limit', name: string) => usage[group+':'+name] || []
  const count = (group: 'listener'|'access'|'limit', name: string) => used(group,name).length
  function add(group: 'listener'|'access'|'limit') {
    const raw = group==='listener'?listenerName:group==='access'?accessName:limitName
    const name = raw.trim()
    if (!validName(name) || ['legacy','public','deny','default'].includes(name)) { error = 'Enter a unique name (letters, digits, underscore; reserved names cannot be used).'; return }
    error=''
    if (group==='listener' && !draft.listener_profiles[name]) { draft.listener_profiles[name]={https:[{address:'127.0.0.1',port:8444}],http:[],http_redirect:false}; listenerName='' }
    if (group==='access' && !draft.access_policies[name]) { draft.access_policies[name]={allow:[]}; accessName='' }
    if (group==='limit' && !draft.limit_policies[name]) { draft.limit_policies[name]={rate:'30r/s',burst:60,nodelay:true,connections:30}; limitName='' }
  }
  function remove(group: 'listener'|'access'|'limit', name: string) {
    if (count(group,name)) { error = name + ' is still used by: ' + used(group,name).join(', '); return }
    if (!confirm('Remove ' + name + '?')) return
    if (group==='listener') delete draft.listener_profiles[name]
    if (group==='access') delete draft.access_policies[name]
    if (group==='limit') delete draft.limit_policies[name]
  }
  function rename(group: 'listener'|'access', from: string, input: HTMLInputElement) {
    const to = input.value.trim()
    if (to === from) return
    const target = group==='listener' ? draft.listener_profiles : draft.access_policies
    if (!validName(to) || ['legacy','public','deny','default'].includes(to) || to in target) { error = 'Choose a valid, unused name.'; input.value = from; return }
    if (count(group,from)) { error = from + ' is still used by: ' + used(group,from).join(', '); input.value = from; return }
    const next = clone(target); const item = next[from]; delete next[from]; next[to] = item
    if (group==='listener') draft.listener_profiles = next as GlobalSettings['listener_profiles']
    else draft.access_policies = next as GlobalSettings['access_policies']
  }
  function endpoints(profile: Listener, protocol: 'http'|'https', values: Endpoint[]) {profile[protocol]=values}
  function number(value:string) {return value.trim() ? Number(value) : 0}
  export function cancel() {
    if (!pendingEdits || confirm('Discard pending location or settings JSON edits?')) onCancel()
  }
  async function save() {
    error=''
    if (pendingEdits) {
      error='Apply or cancel pending default location edits or settings JSON before saving.'
      onSectionChange?.('policies')
      return
    }
    try {
      const next=clone(draft)
      next.allowed_ips=lines(allowed);next.free_subdomains=lines(suffixes)
      if (http.wan && !confirm('Remove the old firmware WAN gate from these settings? Existing router-owned rules must be released by the administrator.')) return
      if(manageHttp) next.http_access={...http,wan:null,externally_managed_wan:http.mode==='always'?false:http.externally_managed_wan}
      else delete next.http_access
      await onSave(next)
    } catch(e) {error=String(e)}
  }
</script>
<form class="modal-form" onsubmit={e=>{e.preventDefault();void save()}} oninvalidcapture={e=>{
  const target=e.target as HTMLElement
  const pane=target.closest<HTMLElement>('[data-global-section]')
  if(pane)onSectionChange?.(pane.dataset.globalSection as 'policies'|'settings')
  for(let el=target.parentElement;el;el=el.parentElement)if(el instanceof HTMLDetailsElement)el.open=true
}}>
  <div class="modal-header">
    <div>
      <div class="eyebrow">NGINX GLOBAL</div>
      <h2 id="global-modal-title">{section === 'settings' ? 'Nginx settings' : 'Shared policies'}</h2>
    </div>
    <button class="small-button" type="button" onclick={cancel}>Close</button>
  </div>
  <div class="modal-body">
    <div class="connection-tabs" aria-label="Global configuration sections" style="margin:0">
      <button type="button" class:active={section === 'policies'} aria-pressed={section === 'policies'} onclick={() => onSectionChange?.('policies')}>Shared policies</button>
      <button type="button" class:active={section === 'settings'} aria-pressed={section === 'settings'} onclick={() => onSectionChange?.('settings')}>Nginx settings</button>
    </div>
    <fieldset class="bare form-stack" {disabled}>
      <div data-global-section="settings" hidden={section!=='settings'}>
        <details class="disclosure" style="margin-top:0" open>
          <summary>Public HTTP / certificate validation</summary>
          <div class="form-stack">
            <p class="muted">Linux firewall and upstream NAT are externally managed. The router-specific firmware WAN gate is not available on Linux. Listener and HTTP lifecycle settings are identical.</p>
            {#if http.wan}<p class="error-inline">This configuration contains a router-only WAN gate. Saving removes it; release existing router-owned rules before migration.</p>{/if}
            <label class="checkbox-row"><input type="checkbox" bind:checked={manageHttp} disabled={snapshot.http_access !== undefined} /> Configure HTTP access lifecycle</label>
            {#if manageHttp}
              <div class="form-grid">
                <div class="form-field"><label for="global-http-mode">HTTP mode</label><select id="global-http-mode" bind:value={http.mode}><option value="off">Off</option><option value="renewal_only">Certificate validation only</option><option value="always">Always on with redirects</option></select></div>
                <div class="form-field"><label for="global-http-listener">Challenge listener</label><select id="global-http-listener" bind:value={http.listener_profile}>{#each listenerNames(draft) as name}<option value={name}>{name}</option>{/each}{#if !listenerNames(draft).includes(http.listener_profile)}<option value={http.listener_profile}>Missing choice: {http.listener_profile}</option>{/if}</select></div>
                <div class="form-field"><label for="global-http-window">Maximum validation window (seconds)</label><input id="global-http-window" type="number" min="60" max="86400" required value={http.window_seconds} oninput={e=>http.window_seconds=number(e.currentTarget.value)}/></div>
              </div>
              <label class="checkbox-row"><input type="checkbox" bind:checked={http.externally_managed_wan} disabled={http.mode!=='renewal_only'}/> WAN access managed externally (validation only)</label>
              {#if http.mode==='renewal_only'}<p class="muted">Validation-only mode closes managed public HTTP outside HTTP-01 batches. Normal HTTP redirects are unavailable. DNS-01 never opens a window.</p>{#if !http.externally_managed_wan}<p class="error-inline" role="alert">HTTP-01 issuance requires explicit external WAN management. Acknowledge this only after configuring the host firewall and upstream ingress.</p>{/if}{:else if http.mode==='off'}<p class="muted">HTTP-01 is disabled. Use DNS-01 or enable certificate validation only.</p>{:else}<p class="muted">Normal HTTP redirects are enabled where configured; external ingress remains operator-managed.</p>{/if}
            {/if}
          </div>
        </details>
        <details class="disclosure">
          <summary>Advanced global settings</summary>
          <div class="form-stack">
            {#each sharedGroups as [title,keys]}
              <details class="disclosure" style="margin-top:0">
                <summary>{title}</summary>
                <NginxFields fields={sharedFields.filter(f => keys.includes(f.key))} bind:value={draft.shared} {disabled}/>
              </details>
            {/each}
            {#if draft.shared.nginx_daemon===false}<p class="error-inline" role="alert">Warning: foreground Nginx prevents startup scripts from continuing. Disable background mode only for a foreground supervisor.</p>{/if}
            <div class="form-field"><label for="shared-suffixes">Shared domain suffixes (one per line)</label><textarea id="shared-suffixes" class="mono" bind:value={suffixes} rows="4"></textarea></div>
          </div>
        </details>
      </div>
      <div data-global-section="policies" class="form-stack" hidden={section!=='policies'}>
        <details class="disclosure" style="margin-top:0">
          <summary>Listener profiles</summary>
          <div class="form-stack">
            <h4>Legacy listener</h4>
            <NginxFields fields={sharedFields.slice(0,3)} bind:value={draft.shared} {disabled}/>
            <p class="muted">Used by: {used('listener','legacy').join(', ') || 'No saved references'}</p>
            {#each Object.entries(draft.listener_profiles) as [name,profile] (name)}
              <div class="editor-card form-stack">
                <div class="resource-heading"><h4>{name}</h4><button class="danger-button small-button" type="button" onclick={()=>remove('listener',name)}>Remove listener</button></div>
                <div class="form-field"><label for={'listener-name-'+name}>Listener name</label><input id={'listener-name-'+name} value={name} required pattern={"[A-Za-z0-9_]{1,32}"} onchange={e=>rename('listener',name,e.currentTarget)}/></div>
                <p class="muted">Used by: {used('listener',name).join(', ') || 'No saved references'}</p>
                {#each ['https','http'] as protocol}
                  {@const p = protocol as 'http'|'https'}
                  <h5>{protocol.toUpperCase()} endpoints</h5>
                  {#each profile[p] as endpoint,i}
                    <div class="editor-row">
                      <div class="form-field"><label for={'ep-addr-'+name+'-'+p+'-'+i}>Listen address</label><input id={'ep-addr-'+name+'-'+p+'-'+i} bind:value={endpoint.address} required/></div>
                      <div class="form-field"><label for={'ep-port-'+name+'-'+p+'-'+i}>Port</label><input id={'ep-port-'+name+'-'+p+'-'+i} type="number" min="1" max="65535" required value={endpoint.port} oninput={e=>endpoint.port=number(e.currentTarget.value)}/></div>
                      <button class="danger-button small-button" type="button" onclick={()=>endpoints(profile,p,profile[p].filter((_,j)=>j!==i))}>Remove endpoint</button>
                    </div>
                  {/each}
                  <div class="panel-actions"><button class="small-button" type="button" onclick={()=>endpoints(profile,p,[...profile[p],{address:'127.0.0.1',port:p==='https'?8444:8080}])}>Add {protocol.toUpperCase()} endpoint</button></div>
                {/each}
                <label class="checkbox-row"><input type="checkbox" bind:checked={profile.http_redirect}/> HTTP redirect</label>
              </div>
            {/each}
            <div class="panel-toolbar" style="margin-top:4px"><div class="form-field search-field"><label for="new-listener-name">New listener name</label><input id="new-listener-name" bind:value={listenerName}/></div><button type="button" onclick={()=>add('listener')}>Add listener</button></div>
          </div>
        </details>
        <details class="disclosure" style="margin-top:0">
          <summary>Client access rules</summary>
          <div class="form-stack">
            <div class="form-field"><label for="legacy-allowed">Legacy allowed IPs/networks (one per line)</label><textarea id="legacy-allowed" class="mono" bind:value={allowed} rows="4"></textarea></div>
            <p class="muted">Used by: {used('access','legacy').join(', ') || 'No saved references'}</p>
            {#each Object.entries(draft.access_policies) as [name,policy] (name)}
              <div class="editor-card form-stack">
                <div class="resource-heading"><h4>{name}</h4><button class="danger-button small-button" type="button" onclick={()=>remove('access',name)}>Remove access rule</button></div>
                <div class="form-field"><label for={'access-name-'+name}>Access rule name</label><input id={'access-name-'+name} value={name} required pattern={"[A-Za-z0-9_]{1,32}"} onchange={e=>rename('access',name,e.currentTarget)}/></div>
                <p class="muted">Used by: {used('access',name).join(', ') || 'No saved references'}</p>
                <div class="form-field"><label for={'access-allow-'+name}>Allowed IPs/networks</label><textarea id={'access-allow-'+name} class="mono" rows="4" value={policy.allow.join('\n')} onchange={e=>policy.allow=lines(e.currentTarget.value)}></textarea></div>
              </div>
            {/each}
            <div class="panel-toolbar" style="margin-top:4px"><div class="form-field search-field"><label for="new-access-name">New access rule name</label><input id="new-access-name" bind:value={accessName}/></div><button type="button" onclick={()=>add('access')}>Add access rule</button></div>
          </div>
        </details>
        <details class="disclosure" style="margin-top:0">
          <summary>Request limit policies</summary>
          <div class="form-stack">
            <p class="muted">Built-in default: 30r/s, burst 60, immediate, 30 concurrent requests.</p>
            {#each Object.entries(draft.limit_policies) as [name,limit] (name)}
              <div class="editor-card form-stack">
                <div class="resource-heading"><h4>{name}</h4><button class="danger-button small-button" type="button" onclick={()=>remove('limit',name)}>Remove limit policy</button></div>
                <p class="muted">Used by: {used('limit',name).join(', ') || 'No saved references'}</p>
                <div class="form-grid">
                  <div class="form-field"><label for={'limit-rate-'+name}>Rate</label><input id={'limit-rate-'+name} bind:value={limit.rate} required placeholder="30r/s"/></div>
                  <div class="form-field"><label for={'limit-burst-'+name}>Burst</label><input id={'limit-burst-'+name} type="number" min="0" max="100000" required value={limit.burst} oninput={e=>limit.burst=number(e.currentTarget.value)}/></div>
                  <div class="form-field"><label for={'limit-conn-'+name}>Concurrent connections</label><input id={'limit-conn-'+name} type="number" min="1" max="65535" required value={limit.connections} oninput={e=>limit.connections=number(e.currentTarget.value)}/></div>
                </div>
                <label class="checkbox-row"><input type="checkbox" bind:checked={limit.nodelay}/> No delay</label>
              </div>
            {/each}
            <div class="panel-toolbar" style="margin-top:4px"><div class="form-field search-field"><label for="new-limit-name">New limit policy name</label><input id="new-limit-name" bind:value={limitName}/></div><button type="button" onclick={()=>add('limit')}>Add limit policy</button></div>
          </div>
        </details>
        <details class="disclosure" style="margin-top:0">
          <summary>Default site settings</summary>
          <div class="form-stack">
            <p class="muted">Changing defaults affects all managed sites that inherit them.</p>
            <NginxPolicyEditor bind:value={draft.site_defaults} global={draft} defaults {disabled} bind:pending={pendingEdits}/>
          </div>
        </details>
      </div>
      <p class="muted">Save validates the full configuration, regenerates managed sites, tests Nginx and reloads if running. Invalid changes are rolled back by the server.</p>
    </fieldset>
  </div>
  <div class="modal-footer">
    {#if error || saveError}<p class="error-inline" role="alert">{error || saveError}</p>{/if}
    <button type="button" onclick={cancel}>{disabled ? 'Close' : 'Cancel'}</button>
    {#if !disabled}<button class="primary" type="submit">Save global settings</button>{/if}
  </div>
</form>
<style>
  [hidden] { display: none !important; }
  .modal-form { display: flex; flex-direction: column; min-height: 0; max-height: inherit; flex: 1 1 auto; }
  .editor-row { display: grid; grid-template-columns: repeat(auto-fit, minmax(160px, 1fr)) auto; gap: 12px; align-items: end; }
  .editor-card { border-top: 1px solid var(--border); padding-top: 14px; margin-top: 14px; }
  .editor-card h4, h4, h5 { margin: 0; font-size: 13.5px; }
  h5 { color: var(--text-secondary); font-size: 12px; text-transform: uppercase; letter-spacing: 0.4px; }
</style>
