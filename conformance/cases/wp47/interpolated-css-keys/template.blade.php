<div @class(["text-{$color}" => $active, "{$color}-light" => $inactive, "{$color}-dark" => $active, 'base'])></div>
<div @style(["color: {$color}" => $active, "--{$shade}-shade: solid" => $active])></div>
