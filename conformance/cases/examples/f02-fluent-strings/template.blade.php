<p>{{ Str::of($slug)->replace('-', ' ')->title()->append('!') }} · {{ Str::of($email)->after('@')->upper() }}</p>
