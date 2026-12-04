<x-dynamic-component :component="$kind" class="mt-4">Hi</x-dynamic-component>
@component('components.demo-alert', ['type' => 'error'])
    @slot('title') Oops @endslot
    Something went wrong.
@endcomponent
