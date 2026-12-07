@php $r = [collect([1])->filter()]; while (true) { $r = [collect([0])->filter()]; break 1; }
@endphp
{{ $r[0] ? 1 : 0 }}
