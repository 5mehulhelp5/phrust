<?php
return [
    'title' => 'About me · Jakub Winkler',
    'lead' => 'I’m a software engineer, open-source maintainer and speaker. I work on Magento at qoliber, and I built Phrust to explore what PHP can reuse between requests.',
    'profiles' => [AUTHOR_GITHUB=>'@jakwinkler on GitHub', 'https://qoliber.com/'=>'qoliber'],
    'sections' => [
        'why' => [
            'Why I built Phrust',
            'Two shoppers open the same product page. They need the same application configuration, routes and service definitions. Each needs a separate cart. How much of the first page load can we reuse for the second shopper?',
            'FrankenPHP was the starting point for Phrust. I wanted to try keeping PHP applications warm in a Rust server and give developers a choice between long-lived processes, threads and a fresh child for each request.',
        ],
        'measuring' => [
            'A benchmark that changed my mind',
            'An early Magento test put Phrust about 30% ahead of FrankenPHP classic. But I’d left out the stack many Magento shops already run. How much would they gain by switching from nginx and PHP-FPM?',
            'I ran all three with the same PHP settings and full-page caching off. Phrust handled 136.5 requests per second. Nginx and PHP-FPM handled 136.8. Across ten rounds, the two traded places. For that store, it was a tie.',
            'That’s why I keep the earlier results in the lab notes and publish the individual runs. When a number looks promising, I want another developer to be able to check it.',
        ],
        'projects' => [
            'Beyond Phrust',
            'I also work on MageBox, a local development environment for Magento. It runs PHP and Nginx on your machine and puts services like databases and search engines in containers.',
            'I wrote Open Source eCommerce: Uncensored about the decisions that shape an online store long after launch, from choosing an agency to living with technical debt.',
        ],
    ],
    'links' => [
        '/compare'=>'Phrust vs FrankenPHP',
        REPO.'/blob/HEAD/docs/benchmark-history.md#2026-08-21--magento-against-the-stack-people-actually-run'=>'Read the Magento lab notes',
        'https://magebox.dev/about.html'=>'MageBox',
        'https://www.amazon.com/dp/B0G4JLN9QL'=>'Open Source eCommerce: Uncensored',
        REPO.'/issues'=>'Report a Phrust issue',
    ],
];
