<ul>@foreach(trans('editor', ['name' => 'ada']) as $key => $label)<li>{{ $key }}={{ $label }}</li>@endforeach</ul>
<ul>@foreach(__('editor.nested', ['name' => 'ada'], 'en') as $key => $label)<li>{{ $key }}={{ $label }}</li>@endforeach</ul>
<ul>@foreach(trans('settings.language_select', ['code' => 'iso']) as $code => $label)<li>{{ $code }}={{ $label }}</li>@endforeach</ul>
<ul>@foreach(trans('settings.list', ['name' => 'ada']) as $index => $label)<li>{{ $index }}={{ $label }}</li>@endforeach</ul>
<p>{{ trans('settings.missing :name', ['name' => 'ada']) }}</p>
