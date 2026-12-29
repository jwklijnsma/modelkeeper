// The few things the pages need script for. No framework, no inline script (CSP).
document.addEventListener('submit', (event) => {
  const message = event.target.dataset.confirm;
  if (message && !window.confirm(message)) event.preventDefault();
});

document.addEventListener('click', (event) => {
  const button = event.target.closest('[data-copy]');
  const source = button && document.getElementById(button.dataset.copy);
  if (!source) return;
  const text = source.textContent.trim();
  const done = () => {
    const label = button.textContent;
    button.textContent = 'Copied';
    setTimeout(() => { button.textContent = label; }, 1500);
  };
  if (navigator.clipboard) {
    navigator.clipboard.writeText(text).then(done);
    return;
  }
  // The clipboard needs https, except on localhost. Select the text, so Ctrl+C works.
  window.getSelection().selectAllChildren(source);
});

// Shows the fields that belong to the chosen kind of project or client.
document.querySelectorAll('[data-kind]').forEach((select) => {
  const sync = () => document.querySelectorAll('[data-for-kind]').forEach((part) => {
    part.classList.toggle('hidden', part.dataset.forKind !== select.value);
  });
  select.addEventListener('change', sync);
  sync();
});
