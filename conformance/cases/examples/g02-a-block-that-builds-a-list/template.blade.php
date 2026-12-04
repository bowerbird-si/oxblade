@php
    $links = [];
    foreach ($sections as $key => $section) {
        if (! $section['enabled']) {
            continue;
        }
        $links[] = ['href' => '#'.$key, 'label' => ucfirst($section['title'])];
    }
    $summary = count($links).' of '.count($sections).' sections';
@endphp
<nav aria-label="{{ $summary }}">@foreach ($links as $link)<a href="{{ $link['href'] }}">{{ $link['label'] }}</a>@endforeach</nav>
