@env('local')<p>Local build</p>@endenv
@production<script defer src="/e.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
