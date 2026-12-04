@props(['label'])
<label {{ $attributes->only('class') }}>{{ $label }}
    <input {{ $attributes->except('class')->merge(['type' => 'text']) }}>
    @if ($attributes->has('required'))<abbr title="required">*</abbr>@endif
</label>
