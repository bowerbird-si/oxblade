@foreach ($cities->groupBy('country') as $country => $group)
<h4>{{ $country }} ({{ $group->count() }})</h4>
@endforeach
<p>{{ $cities->keyBy('slug')->keys()->implode(', ') }}</p>
<p>{{ $cities->mapWithKeys(fn ($c) => [$c->slug => $c->score])->toJson() }}</p>
