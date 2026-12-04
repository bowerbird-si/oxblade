<div x-data="{ open: false, tab: @js($tabs[0]) }" class="widget">
    @foreach ($tabs as $tab)
    <button @click="tab = '{{ $tab }}'" :class="{ 'is-active': tab === '{{ $tab }}' }">{{ ucfirst($tab) }}</button>
    @endforeach
    <div hx-get="/cities/{{ $slug }}/costs" hx-trigger="revealed" hx-swap="outerHTML">Loading…</div>
    <p x-show="open" x-cloak>@{{ not_blade }}</p>
</div>
