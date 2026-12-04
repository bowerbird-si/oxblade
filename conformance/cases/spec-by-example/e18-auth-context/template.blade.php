@auth<a href="/me">Account</a>@else<a href="/login">Sign in</a>@endauth
@can('update', $review)<a href="{{ route('reviews.edit', $review) }}">Edit</a>@endcan
@production<script defer src="/e.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
@context('tenant')<meta name="tenant" content="{{ $value }}">@endcontext
