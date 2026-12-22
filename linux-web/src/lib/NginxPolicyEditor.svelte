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
<div class="policy-grid">
  <label>Access policy<select disabled={disabled} value={accessValue(value)} onchange={e => value=setAccess(value,e.currentTarget.value)}>
    <option value="">Inherit ({accessValue(inherited) || 'legacy'})</option>
    {#each accessNames(global) as name}<option value={name}>{name}</option>{/each}
    {#if accessValue(value) && !accessNames(global).includes(accessValue(value))}<option value={accessValue(value)}>Missing saved choice: {accessValue(value)}</option>{/if}
  </select></label>

</div>
{#if !defaults && kind === 'domain'}
  <label>Domain purpose<select disabled={disabled||pending} value={String(value.disable_root ?? '')} onchange={e=>value=setField(value,'disable_root',e.currentTarget.value===''?undefined:e.currentTarget.value==='true')}>
    <option value="">Inherit ({inherited.disable_root ?? true ? 'Subfolder container' : 'Root application'})</option>
    <option value="false">Reverse proxy</option><option value="true">Subfolder container only</option>
  </select></label>
{/if}
{#if proxy}
  <h3>Proxy capabilities</h3>
  <NginxFields fields={commonFields} bind:value {inherited} {disabled}/>
{/if}
<div hidden={!proxy&&!locationPending&&!routeJsonPending}><details>
  <summary>Locations · {displayedRoutes.length ? displayedRoutes.length + (displayedRoutes.length === 1 ? ' rule' : ' rules') : 'No overrides'}</summary>
  <p class="muted">{value.routes === undefined ? 'Inheriting default routes (editing creates an override)' : routes.length + ' explicit route policies'}. Child rules cannot loosen parent access restrictions.</p>
  <NginxLocations routes={displayedRoutes} inherited={locationInheritance(mergePolicy(inherited,value),{})} {global} disabled={disabled||routeJsonPending||rawPending} bind:pending={locationPending} onChange={setRoutes}/>
  <button type="button" disabled={disabled||pending} onclick={() => setRoutes(undefined)}>Inherit routes</button>
  <button type="button" disabled={disabled||pending} onclick={() => setRoutes([])}>Clear all routes</button>
  <details ontoggle={e => { if (e.currentTarget.open && !routeJsonPending) resetRouteJson() }}>
    <summary>Expert route JSON (optional)</summary>
    <textarea aria-label="Route policies JSON" bind:value={routeText} rows="8" disabled={disabled||locationPending||rawPending}></textarea>
    <button type="button" disabled={disabled||locationPending||rawPending||staleRoutes} onclick={editRoutes}>Apply route JSON to draft</button>
     {#if routeJsonPending||staleRoutes}<button type="button" disabled={disabled} onclick={resetRouteJson}>Cancel route JSON edit</button><p class="muted">{staleRoutes?'Location rules changed; cancel to edit the current draft.':'Apply or cancel the route JSON before saving.'}</p>{/if}
  </details>
  {#if routeError}<p class="form-error" role="alert">{routeError}</p>{/if}
</details></div>{#if !proxy}<p class="muted">Domain container: root returns 404; configure an application on a subdomain or subfolder, or enable root proxying.</p>{/if}
<details><summary>Advanced settings</summary>
  <details><summary>Network & listeners</summary><div class="policy-grid">
  {#if kind !== 'subfolder'}
    <label>Listener profile<select disabled={disabled} value={String(value.listener_profile ?? '')} onchange={e => value=setField(value,'listener_profile',e.currentTarget.value || undefined)}>
      <option value="">Inherit ({String(inherited.listener_profile ?? 'legacy')})</option>
      {#each listenerNames(global) as name}<option value={name}>{name}</option>{/each}
      {#if value.listener_profile && !listenerNames(global).includes(String(value.listener_profile))}<option value={String(value.listener_profile)}>Missing saved choice: {String(value.listener_profile)}</option>{/if}
    </select></label>
  {:else}<p>Listener inherited from the parent domain.</p>{/if}

  </div></details>
  {#each policyGroups as [title,keys]}
    {@const members = fields.filter(f => keys.includes(f.key) && (defaults || f.key !== 'disable_root'))}
    {#if members.length || (proxy && title === 'Authentication & security')}
      <details><summary>{title} · {members.filter(f => value[f.key] !== undefined).length ? members.filter(f => value[f.key] !== undefined).length + ' overrides' : 'Defaults'}</summary>
        <NginxFields fields={members} bind:value {inherited} {disabled}/>
        {#if title === 'Authentication & security'}<div class="policy-grid">  {#if proxy}<label>Restricted Sessions access policy<select disabled={disabled} value={String(value.restricted_sessions_policy ?? '')} onchange={e => value=setField(value,'restricted_sessions_policy',e.currentTarget.value || undefined)}>
    <option value="">Inherit ({String(inherited.restricted_sessions_policy ?? 'legacy')})</option>
    {#each accessNames(global) as name}<option value={name}>{name}</option>{/each}
    {#if value.restricted_sessions_policy && !accessNames(global).includes(String(value.restricted_sessions_policy))}<option value={String(value.restricted_sessions_policy)}>Missing saved choice: {String(value.restricted_sessions_policy)}</option>{/if}
  </select></label>{/if}</div>{/if}
      </details>
    {/if}
  {/each}
<details open={rawOpen} ontoggle={e => { if (e.currentTarget.open && !rawOpen) {if(!rawPending)openRaw();else rawOpen=true} else if (!e.currentTarget.open) rawOpen=false }}>
  <summary>Advanced managed settings JSON</summary>
  <textarea aria-label="Managed settings JSON" bind:value={raw} rows="8" disabled={disabled||locationPending||routeJsonPending}></textarea>
  <button type="button" disabled={disabled||locationPending||routeJsonPending||staleRaw} onclick={applyRaw}>Apply JSON to draft</button>
  {#if rawPending||staleRaw}<button type="button" {disabled} onclick={cancelRaw}>Cancel settings JSON edit</button><p class="muted">{staleRaw?'Structured settings changed; cancel and reopen JSON to use the current draft.':'Apply or cancel the settings JSON before saving.'}</p>{/if}
  {#if rawError}<p class="form-error" role="alert">{rawError}</p>{/if}
</details>
</details>
<style>
  .policy-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin:12px 0}
  details{margin:12px 0}
  textarea{width:100%;font-family:monospace}
</style>
