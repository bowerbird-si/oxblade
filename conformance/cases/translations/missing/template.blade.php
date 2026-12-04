<p>{{ __('Missing & :Name', ['name' => 'ana']) }}</p>
<p>{{ trans('unknown.item') }} / @lang('unknown.item')</p>
<p>{{ trans_choice('one|:count items', 2) }} / @choice('unknown.plural', 7)</p>
<p>@lang
    untranslated
@endlang</p>
