<script lang="ts">
  import NginxFields from './NginxFields.svelte'
  import NginxLocations from './NginxLocations.svelte'
  import {accessNames,listenerNames,accessValue,setAccess,setField,mergePolicy,locationInheritance,policyFields,proxyActive,visiblePolicyFields,commonPolicyKeys,policyGroups,type GlobalSettings,type Settings} from './nginx-config'
  let { value = $bindable({}), global, kind = 'domain', defaults = false, disabled = false, pending = $bindable(false) }:
    {value: Settings; global: GlobalSettings; kind?: string; defaults?: boolean; disabled?: boolean; pending?: boolean} = $props()
  const inherited = $derived(defaults ? {} : global.site_defaults)
  const proxy = $derived(defaults || proxyActive(kind,value,inherited))
  const fields = $derived((defaults ? policyFields : visiblePolicyFields(kind,value,inherited)).map(f => f.key === 'limit_policy' ? {...f, options:['default',...Object.keys(global.limit_policies)]} : f))
  const commonFields = $derived(fields.filter(f => commonPolicyKeys.includes(f.key)))
  let routeText = $state('')
  let routeBaseline = $state('')
  let locationPending = $state(false)
  const routeJsonPending = $derived(routeText!==routeBaseline)
  let routeError = $state('')
  let rawOpen = $state(false)
  let raw = $state('')
  let rawBaseline = $state('')
  const rawPending = $derived(raw!==rawBaseline)
  const staleRaw = $derived(rawOpen && JSON.stringify(value,null,2)!==rawBaseline)
  $effect(()=>{pending=locationPending||routeJsonPending||rawPending})
  let rawError = $state('')
  const routes = $derived(Array.isArray(value.routes) ? value.routes as Settings[] : [])
  const displayedRoutes = $derived(value.routes === undefined && Array.isArray(inherited.routes) ? inherited.routes as Settings[] : routes)
  const routeSource = $derived(JSON.stringify(displayedRoutes,null,2))
  const staleRoutes = $derived(routeSource!==routeBaseline)
  function resetRouteJson() {routeText=routeSource;routeBaseline=routeText;routeError=''}
  function setRoutes(next: Settings[] | undefined) { value = setField(value,'routes',next); resetRouteJson() }
  function editRoutes() {
    try {
      if(staleRoutes)throw new Error('Location rules changed. Cancel or reopen JSON to use the current draft.')
      const parsed: unknown = JSON.parse(routeText)
      if (!Array.isArray(parsed) || parsed.some(r => !r || typeof r !== 'object' || Array.isArray(r))) throw new Error('Routes must be an array of objects')
      setRoutes(parsed as Settings[])
    } catch(e) { routeError = String(e) }
  }
  function openRaw() { raw = JSON.stringify(value,null,2); rawBaseline=raw; rawError = ''; rawOpen = true }
  function cancelRaw(){raw=rawBaseline;rawError='';rawOpen=false}
  function applyRaw() {
    try {
      if(staleRaw)throw new Error('Structured settings changed. Reopen JSON to edit the latest draft.')
      const parsed: unknown = JSON.parse(raw)
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('Settings must be an object')
      value = parsed as Settings; rawBaseline=raw; rawOpen = false; rawError = ''; resetRouteJson()
    } catch(e) { rawError = String(e) }
  }
</script>
<div class="form-stack">
  <div class="form-grid">
    <div class="form-field">
      <label for="policy-access">Access policy</label>
      <select id="policy-access" disabled={disabled} value={accessValue(value)} onchange={e => value=setAccess(value,e.currentTarget.value)}>
        <option value="">Inherit ({accessValue(inherited) || 'legacy'})</option>
        {#each accessNames(global) as name}<option value={name}>{name}</option>{/each}
        {#if accessValue(value) && !accessNames(global).includes(accessValue(value))}<option value={accessValue(value)}>Missing saved choice: {accessValue(value)}</option>{/if}
      </select>
    </div>
    {#if !defaults && kind === 'domain'}
      <div class="form-field">
        <label for="policy-domain-purpose">Domain purpose</label>
        <select id="policy-domain-purpose" disabled={disabled||pending} value={String(value.disable_root ?? '')} onchange={e=>value=setField(value,'disable_root',e.currentTarget.value===''?undefined:e.currentTarget.value==='true')}>
          <option value="">Inherit ({inherited.disable_root ?? true ? 'Subfolder container' : 'Root application'})</option>
          <option value="false">Reverse proxy</option><option value="true">Subfolder container only</option>
        </select>
      </div>
    {/if}
  </div>
  {#if proxy}
    <div class="subsection" style="margin-top:4px;padding-top:14px">
      <h3>Proxy capabilities</h3>
      <NginxFields fields={commonFields} bind:value {inherited} {disabled}/>
    </div>
  {/if}
  <div hidden={!proxy&&!locationPending&&!routeJsonPending}>
    <details class="disclosure" style="margin-top:0">
      <summary>Locations · {displayedRoutes.length ? displayedRoutes.length + (displayedRoutes.length === 1 ? ' rule' : ' rules') : 'No overrides'}</summary>
      <div class="form-stack">
        <p class="muted">{value.routes === undefined ? 'Inheriting default routes (editing creates an override)' : routes.length + ' explicit route policies'}. Child rules cannot loosen parent access restrictions.</p>
        <NginxLocations routes={displayedRoutes} inherited={locationInheritance(mergePolicy(inherited,value),{})} {global} disabled={disabled||routeJsonPending||rawPending} bind:pending={locationPending} onChange={setRoutes}/>
        <div class="panel-actions">
          <button class="small-button" type="button" disabled={disabled||pending} onclick={() => setRoutes(undefined)}>Inherit routes</button>
          <button class="small-button" type="button" disabled={disabled||pending} onclick={() => setRoutes([])}>Clear all routes</button>
        </div>
        <details class="disclosure" style="margin-top:0" ontoggle={e => { if (e.currentTarget.open && !routeJsonPending) resetRouteJson() }}>
          <summary>Expert route JSON (optional)</summary>
          <div class="form-stack">
            <textarea class="mono" aria-label="Route policies JSON" bind:value={routeText} rows="8" disabled={disabled||locationPending||rawPending}></textarea>
            <div class="panel-actions">
              <button class="small-button" type="button" disabled={disabled||locationPending||rawPending||staleRoutes} onclick={editRoutes}>Apply route JSON to draft</button>
              {#if routeJsonPending||staleRoutes}<button class="small-button" type="button" disabled={disabled} onclick={resetRouteJson}>Cancel route JSON edit</button>{/if}
            </div>
            {#if routeJsonPending||staleRoutes}<p class="muted">{staleRoutes?'Location rules changed; cancel to edit the current draft.':'Apply or cancel the route JSON before saving.'}</p>{/if}
          </div>
        </details>
        {#if routeError}<p class="error-inline" role="alert">{routeError}</p>{/if}
      </div>
    </details>
  </div>
  {#if !proxy}<p class="muted">Domain container: root returns 404; configure an application on a subdomain or subfolder, or enable root proxying.</p>{/if}
  <details class="disclosure" style="margin-top:0">
    <summary>Advanced settings</summary>
    <div class="form-stack">
      <details class="disclosure" style="margin-top:0">
        <summary>Network & listeners</summary>
        {#if kind !== 'subfolder'}
          <div class="form-grid">
            <div class="form-field">
              <label for="policy-listener">Listener profile</label>
              <select id="policy-listener" disabled={disabled} value={String(value.listener_profile ?? '')} onchange={e => value=setField(value,'listener_profile',e.currentTarget.value || undefined)}>
                <option value="">Inherit ({String(inherited.listener_profile ?? 'legacy')})</option>
                {#each listenerNames(global) as name}<option value={name}>{name}</option>{/each}
                {#if value.listener_profile && !listenerNames(global).includes(String(value.listener_profile))}<option value={String(value.listener_profile)}>Missing saved choice: {String(value.listener_profile)}</option>{/if}
              </select>
            </div>
          </div>
        {:else}<p class="muted">Listener inherited from the parent domain.</p>{/if}
      </details>
      {#each policyGroups as [title,keys]}
        {@const members = fields.filter(f => keys.includes(f.key) && (defaults || f.key !== 'disable_root'))}
        {#if members.length || (proxy && title === 'Authentication & security')}
          <details class="disclosure" style="margin-top:0">
            <summary>{title} · {members.filter(f => value[f.key] !== undefined).length ? members.filter(f => value[f.key] !== undefined).length + ' overrides' : 'Defaults'}</summary>
            <div class="form-stack">
              <NginxFields fields={members} bind:value {inherited} {disabled}/>
              {#if title === 'Authentication & security' && proxy}
                <div class="form-grid">
                  <div class="form-field">
                    <label for="policy-restricted">Restricted Sessions access policy</label>
                    <select id="policy-restricted" disabled={disabled} value={String(value.restricted_sessions_policy ?? '')} onchange={e => value=setField(value,'restricted_sessions_policy',e.currentTarget.value || undefined)}>
                      <option value="">Inherit ({String(inherited.restricted_sessions_policy ?? 'legacy')})</option>
                      {#each accessNames(global) as name}<option value={name}>{name}</option>{/each}
                      {#if value.restricted_sessions_policy && !accessNames(global).includes(String(value.restricted_sessions_policy))}<option value={String(value.restricted_sessions_policy)}>Missing saved choice: {String(value.restricted_sessions_policy)}</option>{/if}
                    </select>
                  </div>
                </div>
              {/if}
            </div>
          </details>
        {/if}
      {/each}
      <details class="disclosure" style="margin-top:0" open={rawOpen} ontoggle={e => { if (e.currentTarget.open && !rawOpen) {if(!rawPending)openRaw();else rawOpen=true} else if (!e.currentTarget.open) rawOpen=false }}>
        <summary>Advanced managed settings JSON</summary>
        <div class="form-stack">
          <textarea class="mono" aria-label="Managed settings JSON" bind:value={raw} rows="8" disabled={disabled||locationPending||routeJsonPending}></textarea>
          <div class="panel-actions">
            <button class="small-button" type="button" disabled={disabled||locationPending||routeJsonPending||staleRaw} onclick={applyRaw}>Apply JSON to draft</button>
            {#if rawPending||staleRaw}<button class="small-button" type="button" {disabled} onclick={cancelRaw}>Cancel settings JSON edit</button>{/if}
          </div>
          {#if rawPending||staleRaw}<p class="muted">{staleRaw?'Structured settings changed; cancel and reopen JSON to use the current draft.':'Apply or cancel the settings JSON before saving.'}</p>{/if}
          {#if rawError}<p class="error-inline" role="alert">{rawError}</p>{/if}
        </div>
      </details>
    </div>
  </details>
</div>
