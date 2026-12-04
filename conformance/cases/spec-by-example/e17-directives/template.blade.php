<p>@money($price)</p>
@weekend($day)<p>Closed</p>@elseweekend('Sun')<p>Sunday</p>@else<p>Open</p>@endweekend
@unlessweekend($day)<p>Weekday</p>@endweekend
