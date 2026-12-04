<a href="#{{ $key }}" :class="{ 'is-active': tab === '{{ $key }}' }" @click="tab = '{{ $key }}'">{{ $label }}</a>
<x-ui.pill x-show="open" ::class="{ 'is-on': open }" @click="open = false">Pill</x-ui.pill>
<p>Email us @ the form, or write @@media in CSS.</p>
