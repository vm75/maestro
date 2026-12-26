<script lang="ts">
  import { setField, settingValue, type Field, type Settings } from './nginx-config'
  let { fields, value = $bindable({}), inherited = {}, disabled = false }:
    {fields: Field[]; value: Settings; inherited?: Settings; disabled?: boolean} = $props()
  function update(field: Field, raw: string) { value = setField(value, field.key, settingValue(field, raw)) }
</script>
<div class="form-grid">
  {#each fields as field (field.key)}
    <div class="form-field">
      <label>{field.label}
        {#if field.type === 'bool' || field.type === 'select'}
          <select disabled={disabled} value={value[field.key] === undefined ? '' : String(value[field.key])} onchange={event => value = setField(value, field.key, event.currentTarget.value === '' ? undefined : settingValue(field,event.currentTarget.value))}>
            <option value="">Inherit ({String(inherited[field.key] ?? field.fallback ?? 'default')})</option>
            {#if field.type === 'select' && value[field.key] !== undefined && !(field.options || []).includes(String(value[field.key]))}<option value={String(value[field.key])}>Missing saved choice: {String(value[field.key])}</option>{/if}
            {#each (field.type === 'bool' ? ['true','false'] : field.options || []) as choice}
              <option value={choice}>{field.type === 'bool' ? choice === 'true' ? 'Yes' : 'No' : choice}</option>
            {/each}
          </select>
        {:else}
          <input type="text" inputmode={field.type === 'number' ? 'numeric' : 'text'} disabled={disabled || value[field.key] === undefined} value={String(value[field.key] ?? '')} placeholder={String(inherited[field.key] ?? field.fallback ?? '')} oninput={event => update(field,event.currentTarget.value)} />
        {/if}
      </label>
      {#if field.type !== 'bool' && field.type !== 'select'}
        <label class="checkbox-row override"><input type="checkbox" checked={value[field.key] !== undefined} disabled={disabled} onchange={event => value = setField(value,field.key,event.currentTarget.checked ? inherited[field.key] ?? field.fallback ?? (field.type === 'number' ? 1 : '') : undefined)} /> Override inherited value</label>
      {/if}
      {#if field.help}<details class="field-help"><summary>Help</summary><small>{field.help}</small></details>{/if}
    </div>
  {/each}
</div>
<style>
  .override { font-size: 11.5px; color: var(--muted); }
  .field-help { margin-top: 2px; font-size: 11.5px; color: var(--muted); }
  .field-help summary { cursor: pointer; font-weight: 500; color: var(--muted); display: inline-block; }
  .field-help small { display: block; margin-top: 4px; line-height: 1.45; }
</style>
