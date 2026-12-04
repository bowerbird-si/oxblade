@json($attributes->all(['data-editor', 'id', 'missing']))
@json($attributes->all(null))
@json(iterator_to_array($attributes->getIterator()))
@json($attributes->jsonSerialize())
@json($attributes->onlyProps(['id' => null])->all())
@json($attributes->exceptProps(['id' => null])->all())
{{ $attributes->first(fn () => throw new RuntimeException('called')) }}
{{ $attributes->get('missing', fn () => 'fallback') }}
{{ $attributes->offsetExists('id') ? $attributes->offsetGet('id') : 'missing' }}
{{ $attributes->when(true)->only('id') }}
{{ $attributes->unless()->has('missing')->except('id') }}
@php($attributes->setAttributes(['class' => 'replacement', 'attributes' => $attributes]))
@php($attributes->offsetSet('role', 'group'))
@php($attributes->offsetUnset('id'))
{{ $attributes() }}
