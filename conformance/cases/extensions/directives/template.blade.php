@pair(1 + 2, 'a,b')
@badge('<&')
@unlessweekend('Mon')<i>weekday</i>@elseweekend('Sun')<i>weekend</i>@endweekend
@if (Blade::check('weekend', 'Sun'))<em>yes</em>@endif
