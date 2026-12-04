@props(['crumbs'])
@php
$items = [];
foreach ($crumbs as $i => $crumb) {
    $row = ['@type' => 'ListItem', 'position' => $i + 1, 'name' => $crumb[0]];
    if ($crumb[1]) { $row['item'] = $crumb[1]; }
    $items[] = $row;
}
$schema = ['@context' => 'https://schema.org', '@type' => 'BreadcrumbList', 'itemListElement' => $items];
@endphp
<script type="application/ld+json">@json($schema, JSON_UNESCAPED_SLASHES)</script>
