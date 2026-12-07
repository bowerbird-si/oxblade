@php $r = [collect([])]; $values = ['key' => (string)$r[0]]; ['key' => $v] = $values;
@endphp
{{ $v }}
