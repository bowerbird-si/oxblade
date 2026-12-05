<div>
@isset($members[0])
    @foreach($members[0] as $member)
        {{ $member }}
    @endforeach
@endisset
</div>
