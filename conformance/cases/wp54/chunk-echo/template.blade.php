{{ collect(['a','b'])->chunk(1)->first() }}|{{ collect(['a','b'])->chunk(1)->last() }}|{{ collect(['a','b'])->chunk(1)->get(1) }}|{{ collect(['a','b'])->chunk(1)[1] }}
@foreach(collect(['a','b','c'])->skip(1)->chunk(1) as $group){{ $group }}@endforeach
@foreach(collect(['a','b','c'])->skip(1)->chunk(1)->skip(1)->values() as $key => $group){{ $key }}:{{ $group }}@endforeach
@php($groups = collect(['a','b'])->chunk(1))
{{ $groups->first() }}|{{ collect([])->chunk(1)->first() }}|{{ collect(['a','b'])->chunk(1)->chunk(1)->last()->first() }}
