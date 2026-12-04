<dl>
@foreach ($costs as $item => $price)
    <dt>{{ $item }}</dt><dd>€{{ number_format($price, 2) }}</dd>
@endforeach
</dl>
