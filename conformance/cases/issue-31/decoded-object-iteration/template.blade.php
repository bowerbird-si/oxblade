@foreach (json_decode('{"theme":"dark"}') as $key => $value){{ $key }}={{ $value }}@endforeach
|@foreach (json_decode('{"z":1,"a":2,"1":3}') as $key => $value){{ $key }}={{ $value }};@endforeach
