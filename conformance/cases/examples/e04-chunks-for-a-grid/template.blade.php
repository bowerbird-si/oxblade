@foreach ($photos->chunk(2) as $row)
<div class="row">@foreach ($row as $photo)<img src="{{ $photo }}">@endforeach</div>
@endforeach
