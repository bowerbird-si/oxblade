@pushIf($maps, 'scripts')<script src="/vendor/maplibre.js"></script>@endPushIf
@prepend('scripts')<script src="/js/app.js"></script>@endprepend
@hasstack('scripts')<div id="scripts">@stack('scripts')</div>@endif
@hasstack('styles')<div id="styles">@stack('styles')</div>@endif
