<?php
// A bootstrap that allocates like a real framework does: a large graph of
// arrays, strings and objects that the application keeps for its lifetime.
// The `usleep` fixture is useless for memory measurement - it allocates nothing,
// so there is no heap to share.

class Product
{
    public function __construct(
        public readonly int $id,
        public readonly string $sku,
        public readonly string $name,
        public readonly array $attributes,
    ) {
    }
}

$catalog = [];
for ($i = 0; $i < 60000; $i++) {
    $catalog[$i] = new Product(
        $i,
        sprintf('SKU-%08d', $i),
        "Product number $i with a reasonably long descriptive name",
        ['colour' => 'blue', 'size' => $i % 40, 'tags' => ['new', 'sale', 'featured']],
    );
}
$GLOBALS['catalog'] = $catalog;

// A second structure, to mimic a DI container's service map.
$services = [];
for ($i = 0; $i < 20000; $i++) {
    $services["service.number.$i"] = [
        'class' => "Vendor\\Module\\Service{$i}",
        'arguments' => ['config' => str_repeat('x', 64), 'shared' => true],
    ];
}
$GLOBALS['services'] = $services;
