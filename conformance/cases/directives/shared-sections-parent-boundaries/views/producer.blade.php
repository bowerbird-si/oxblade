@section('cross'){{ $at }}@parent(){{ $parent_text }}@stop
@section('left'){{ $at }}@parent()!@stop
@section('split'){{ $at }}@parent(){{ $at }}@parent(){{ $word }}@stop
@section('start')@parent(){{ $escaped_parent }}@stop
@section('tail'){{ $escaped_parent }}@parent()@stop
@section('duplicate')@parent()@parent(){{ $escaped_parent }}@stop