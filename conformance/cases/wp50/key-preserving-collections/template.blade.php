{{ collect(['a','b'])->skip(1) }}|{{ collect(['a','b'])->slice(-1) }}|{{ collect(['a','b'])->take(-1) }}
{{ collect(['a','b'])->reject(fn ($x) => $x === 'a') }}|{{ collect([false,'b'])?->filter() }}
{{ (false ? collect(['a']) : null)?->filter() ?? 'none' }}|{{ collect(['0','x'])->filter(fn ($x) => $x) }}
{{ collect([1,2])->chunk(1) }}|{{ collect([1,2])->chunk(1, false) }}|{{ collect([1,2])->chunk(0) }}
{{ collect(['a','b'])->except(0) }}|{{ collect(['a','b'])->only(1) }}|{{ collect([3,1,2])->sort() }}
@foreach (collect(['a','b'])->skip(1) as $key => $value){{ $key }}={{ $value }}@endforeach

{{ collect([3,3,2])->unique() }}|@json(collect(['a','b'])->reject(fn ($x) => $x === 'a'))
@foreach (collect(['a','b'])->skip(1) as $key => $value){{ $key === 1 ? 'int' : 'other' }}:{{ $value }}@endforeach

@foreach (collect(['a','b'])->skip(1) as $key => $value)@json(compact('key'))@endforeach
