<section class="usage" id="resources" aria-labelledby="usage-heading">
  <div class="wrap">
    <div class="eyebrow">Phrust vs FrankenPHP</div>
    <div class="section-top">
      <h2 id="usage-heading">Memory and CPU usage</h2>
      <?= plainLink('/benchmarks#method', 'How we measured') ?>
    </div>
    <p>Median of <?= $report['samples'] ?> runs with <?= $report['workers'] ?> workers and <?= $report['connections'] ?> connections. Lower is better in every table.</p>
    <div class="usage-tables">
      <?php foreach ([
          'pss_mib' => ['memory', 'PSS in MiB'],
          'cycles_per_request' => ['chip', 'Cycles per request'],
          'cpu_us' => ['timer', 'µs per request'],
      ] as $field=>[$symbol, $unit]): ?>
        <table data-usage="<?= $field ?>">
          <caption>
            <span><?= icon($symbol, 23) ?><?= METRICS[$field][0] ?></span>
            <small><?= $unit ?></small>
          </caption>
          <thead>
            <tr>
              <th scope="col">Server</th>
              <?php foreach ($report['routes'] as $key=>$route): ?>
                <th scope="col"><img src="/assets/<?= $key ?>.svg" width="15" height="15" alt=""><?= ucfirst($key) ?></th>
              <?php endforeach ?>
            </tr>
          </thead>
          <tbody>
            <?php foreach (['Phrust', 'FrankenPHP'] as $server): ?>
              <tr>
                <th scope="row"><?= $server ?></th>
                <?php foreach ($report['routes'] as $route): ?>
                  <td><?= number_format($route['servers'][$server]['median'][$field], METRICS[$field][2]) ?></td>
                <?php endforeach ?>
              </tr>
            <?php endforeach ?>
          </tbody>
          <tfoot>
            <tr>
              <th scope="row">Phrust savings</th>
              <?php foreach ($report['routes'] as $route):
                  $baseline = $route['servers']['FrankenPHP']['median'][$field];
                  $savings = 100 * (1 - $route['servers']['Phrust']['median'][$field] / $baseline);
              ?>
                <td><?= number_format($savings, 1) ?>%</td>
              <?php endforeach ?>
            </tr>
          </tfoot>
        </table>
      <?php endforeach ?>
    </div>
    <p class="usage-note">Phrust ran in-process with 36 PHP extensions. FrankenPHP ran with 78. Memory is proportional set size (PSS) after each run. Savings compare the two medians for the same route.</p>
  </div>
</section>
