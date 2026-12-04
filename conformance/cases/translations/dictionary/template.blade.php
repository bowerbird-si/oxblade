<p>{{ __('Welcome, :name', ['name' => 'ana & jo']) }}</p>
<p>{{ __('Welcome, :name', ['name' => 'ana & jo'], '') }}</p>
<p>{{ trans('messages.fallback.line') }} / @lang('messages.fallback.line', [], 'en')</p>
<p>{{ __('JSON only in English') }} / {{ __('JSON only in English', [], 'en') }}</p>
<p>{{ trans('messages.scalar', ['enabled' => true, 'price' => 1.0e15]) }}</p>
<p>{{ trans_choice('messages.fraction', 1.5, ['name' => '<Ada>']) }} / @choice('messages.fraction', 1.5, ['name' => '<Ada>'])</p>
<p>{{ trans_choice('messages.plural', 22, [], 'ru') }} / {{ trans_choice('messages.fallback_plural', 2) }}</p>
<p>@choice('messages.runtime_count', 2, ['count' => 'two'])</p>
<p>@choice('messages.runtime_count', 2, ['count' => null])</p>
<p>@lang('A label: :value', ['value' => 'A & B'])</p>
<p>@lang(['value' => 'A & B']) A label: :value @endlang</p>
<p>@lang
    Block message
@endlang</p>
