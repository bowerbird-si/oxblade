@props(['rows' => 5])
@for($i = 0; $i < $rows; $i++)
    <i>{{ $i < $rows - 1 ? 'more' : 'last' }}</i>
@endfor
