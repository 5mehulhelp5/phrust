<figure class="amp-timeline">
  <figcaption>One PHP worker <span>Illustrative timing</span></figcaption>
  <input id="amp-overlap" type="checkbox" checked>
  <label for="amp-overlap">Allow a second request while waiting</label>
  <div class="amp-lanes">
    <div><b>EUR</b><div class="amp-track"><span>20 ms</span></div></div>
    <div><b>PLN</b><div class="amp-track"><span>5 ms</span></div></div>
    <div aria-hidden="true"><b></b><div class="amp-scale"><span>0</span><span>5</span><span>10</span><span>15</span><span>20</span><span>25 ms</span></div></div>
  </div>
  <div class="amp-result" aria-live="polite">
    <span>PLN finishes at 10 ms. EUR finishes at 20 ms.</span>
    <span>PLN queues until EUR finishes at 20 ms, then finishes at 25 ms.</span>
  </div>
</figure>
