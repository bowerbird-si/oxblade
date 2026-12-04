@auth<a href="/profile">Account</a>@else<a href="/login">Sign in</a>@endauth
@can('update', $review)<a href="{{ route('feedback.edit', $review) }}">Edit</a>@endcan
@production<script defer src="/js/site.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
@context('tenant')<meta name="tenant" content="{{ $value }}">@endcontext
