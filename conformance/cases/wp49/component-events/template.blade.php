@php($url = '/notes?x=1&y=2')
<x-event-button @click="load('{{ $url }}')" @keydown.enter="show('item-{{ 2 + 3 }}')" ::data-preview="'{{ 'ready' }}'" />
