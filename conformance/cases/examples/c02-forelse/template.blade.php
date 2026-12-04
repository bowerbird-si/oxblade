<ul>
@forelse ($events as $event)
    <li>{{ $event }}</li>
@empty
    <li>Nothing planned</li>
@endforelse
</ul>
