<html>
<title>@yield('title', 'Nomad')</title>
<body>
    @section('sidebar')
        <p>Main sidebar</p>
    @show
    <main>@yield('content')</main>
    @hasSection('footer')<footer>@yield('footer')</footer>@endif
</body>
</html>
