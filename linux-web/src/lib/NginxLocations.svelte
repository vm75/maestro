<script lang="ts">
  import NginxFields from './NginxFields.svelte'
  import NestedLocations from './NginxLocations.svelte'
  import {accessNames,accessValue,setAccess,setField,clone,mergePolicy,locationInheritance,policyFields,policyGroups,commonPolicyKeys,type GlobalSettings,type Settings} from './nginx-config'
  let { routes, inherited, global, disabled = false, depth = 0, onChange, pending: hasPending = $bindable(false) }:
    {routes: Settings[]; inherited: Settings; global: GlobalSettings; disabled?: boolean; depth?: number; onChange: (routes: Settings[]) => void; pending?: boolean} = $props()
  const fields = $derived(policyFields.filter(f=>!f.domainOnly).map(f=>f.key==='limit_policy'?{...f,options:['default',...Object.keys(global.limit_policies)]}:f))
  let draft = $state<Settings>({})
  let editing = $state<number|null>(null)
  let path = $state('')
  let match = $state('exact')
  let access = $state('deny')
  let includeSubpaths = $state(true)
  let error = $state('')
  let childPending = $state(false)
  let childGeneration = $state(0)
  const pending = $derived(editing!==null || !!path.trim() || Object.keys(draft).length>0 || childPending)
  const children = $derived(Array.isArray(draft.children) ? draft.children as Settings[] : [])
  const inheritedFields = $derived(locationInheritance(inherited,draft))
  const rate = $derived(draft.rate_limit as {zone?:string;burst?:number}|undefined)
  $effect(()=>{hasPending=pending})
  function reset(){editing=null;draft={};path='';match='exact';access='deny';includeSubpaths=true;error='';childPending=false;childGeneration++}
  function edit(route:Settings,index:number){
    editing=index;draft=clone(route);path=String(route.path??'');match=String(route.match??'prefix');access=accessValue(route);error=''
  }
  function setRate(key:'zone'|'burst',value:string){
    const next={...rate}
    if(key==='zone')next.zone=value
    else if(value==='')delete next.burst
    else next.burst=Number(value)
    draft=setField(draft,'rate_limit',next)
  }
  function save(){
    if(childPending){error='Apply or cancel the nested location first.';return}
    const location=path.trim()
    if(!location.startsWith('/') || location.length>1024 || /[^\x21-\x7e]|[;{}#"']/.test(location)){error='Enter an application-relative path starting with / (including for regex matches).';return}
    let next: Settings={...draft,path:location,match}
    if(editing!==null && routes[editing] && access===accessValue(routes[editing])) {
      // Retain an unchanged legacy access flag.
    } else next=setAccess(next,access)
    if(access==='deny' && Array.isArray(next.children) && !next.children.length)delete next.children
    if(access==='deny' && Object.keys(next).some(key=>!['path','match','access_policy'].includes(key))){error='A blocked location cannot contain proxy overrides or children. Remove them first.';return}
    if(rate && (!/^[A-Za-z0-9_]+$/.test(rate.zone||'') || (rate.burst!==undefined && (!Number.isInteger(rate.burst)||rate.burst<0||rate.burst>100000)))){error='Enter a valid rate limit zone and optional burst (0–100000).';return}
    if(children.length && match==='exact'){error='Exact locations cannot contain nested locations. Choose a prefix or regex match.';return}
    const base=location.replace(/[/]+$/,'')
    const additions=editing===null && includeSubpaths && match==='exact' && base ? [{...next,path:base},{...next,path:base+'/',match:'prefix'}] : [next]
    const remaining=routes.filter((_,i)=>i!==editing)
    if(remaining.length+additions.length>128){error='At most 128 locations are allowed at each level.';return}
    if(additions.some(addition=>remaining.some(route=>route.path===addition.path&&(route.match||'prefix')===addition.match))){error='A matching location already exists. Edit it instead.';return}
    onChange(editing===null?[...routes,...additions]:routes.map((route,i)=>i===editing?next:route));reset()
  }
</script>
{#each routes as route,i}
  <div class="route-row"><code>{String(route.path??'')}</code> · {String(route.match??'prefix')} · {accessValue(route)||'inherit'}
    {#if Array.isArray(route.children)&&route.children.length}<small>{route.children.length} nested</small>{/if}
    <button type="button" disabled={disabled||pending} onclick={()=>edit(route,i)}>Edit</button>
    <button type="button" disabled={disabled||pending} onclick={()=>{onChange(routes.filter((_,j)=>j!==i));reset()}}>Remove</button>
  </div>
{/each}
<div class="policy-grid">
  <label>Path<input bind:value={path} placeholder="/admin" {disabled}/></label>
  <label>Match<select bind:value={match} {disabled}><option value="prefix">Prefix</option><option value="exact">Exact</option><option value="regex">Regex</option><option value="regex_i">Case-insensitive regex</option></select></label>
  <label>Location access rule<select bind:value={access} {disabled}><option value="">Inherit parent access</option>{#each accessNames(global) as name}<option value={name}>{name}</option>{/each}{#if access&&!accessNames(global).includes(access)}<option value={access}>Missing saved choice: {access}</option>{/if}</select></label>
</div>
{#if editing===null&&match==='exact'}<label class="route-row"><input type="checkbox" bind:checked={includeSubpaths} {disabled}/> Include subpaths</label>{/if}
{#if access!=='deny' || childPending || Object.keys(draft).some(k=>!['path','match','access_policy','enable_lanonly'].includes(k))}
  <details><summary>Override location settings</summary>
    <details><summary>Proxy capabilities</summary><NginxFields fields={fields.filter(f=>commonPolicyKeys.includes(f.key))} bind:value={draft} inherited={inheritedFields} {disabled}/></details>
    {#each policyGroups as [title,keys]}
      {@const members=fields.filter(f=>keys.includes(f.key))}
      {#if members.length}
        <details><summary>{title}</summary>
          <NginxFields fields={members} bind:value={draft} inherited={inheritedFields} {disabled}/>
          {#if title==='Authentication & security'}
            <label class="route-row"><input type="checkbox" checked={rate!==undefined} {disabled} onchange={e=>draft=setField(draft,'rate_limit',e.currentTarget.checked?{zone:''}:undefined)}/> Supplemental location rate limit</label>
            {#if rate}<div class="policy-grid"><label>Rate limit zone<input value={rate.zone??''} {disabled} oninput={e=>setRate('zone',e.currentTarget.value)} placeholder="wplogin"/></label><label>Burst (optional)<input type="number" min="0" max="100000" value={rate.burst??''} {disabled} oninput={e=>setRate('burst',e.currentTarget.value)}/></label></div>{/if}
          {/if}
        </details>
      {/if}
    {/each}
  </details>
  {#if depth<7 && (match!=='exact'||children.length||childPending)}
    <details><summary>Nested locations · {children.length}</summary>
      <p class="muted">Paths are relative to the application mount, not the parent path. Child access cannot widen parent restrictions. Apply the parent rule to keep nested edits.</p>
      {#key childGeneration}<NestedLocations routes={children} inherited={mergePolicy(inheritedFields,setAccess(draft,access))} {global} {disabled} depth={depth+1} bind:pending={childPending} onChange={next=>draft=setField(draft,'children',next.length?next:undefined)}/>{/key}
    </details>
  {/if}
{/if}
<button type="button" {disabled} onclick={save}>{editing===null?'Add path rule':'Update path rule'}</button>
{#if pending}<button type="button" {disabled} onclick={reset}>Cancel path edit</button><p class="muted">Apply or cancel this location before saving.</p>{/if}
{#if error}<p class="form-error" role="alert">{error}</p>{/if}
<style>
  .policy-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin:12px 0}
  .route-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin:6px 0}
  details{margin:10px 0;padding:8px;border:1px solid var(--border,#8884);border-radius:6px}
</style>
