'use strict';
// The chart and table are server-rendered. A single native range control
// lets keyboard and touch users inspect the same months as pointer users.
{
    const cursor = document.querySelector('#inspect-month');
    const months = document.querySelectorAll('.month-value');
    const output = document.querySelector('.history-detail output');
    const counters = document.querySelectorAll('[data-readout]');
    function inspect(index) {
        const month = months[index];
        cursor.value = index;
        cursor.setAttribute('aria-valuetext', month.textContent.trim());
        output.textContent = month.dataset.month;
        counters.forEach(el => el.textContent = month.dataset[el.dataset.readout]);
        months.forEach(el => el.parentNode.classList.toggle('selected', el === month));
    }
    function point(event) {
        const box = cursor.getBoundingClientRect();
        const index = Math.floor((event.clientX - box.left) * months.length / box.width);
        inspect(Math.max(0, Math.min(months.length - 1, index)));
    }
    cursor.hidden = false;
    inspect(cursor.valueAsNumber);
    cursor.addEventListener('input', () => inspect(cursor.valueAsNumber));
    cursor.addEventListener('pointermove', point);
    cursor.addEventListener('click', point);
}
