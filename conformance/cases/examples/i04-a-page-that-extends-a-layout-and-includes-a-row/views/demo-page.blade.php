@extends('demo-layout')
@section('title', $city->name.' cost of living')
@section('content')
    @include('demo-row', ['label' => 'Rent', 'value' => number_format($city->rent)])
@endsection
