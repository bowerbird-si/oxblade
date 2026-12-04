@env('local')<p>Local build</p>@endenv
@production<script defer src="/js/site.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
