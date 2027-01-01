export const styles = `
.er {
  --er-ink: var(--situate-ink); --er-muted: var(--situate-muted); --er-line: var(--situate-line);
  --er-paper: var(--situate-paper); --er-surface: var(--situate-surface);
  --er-accent: var(--situate-accent-strong, var(--situate-violet-deep));
  --er-tint: color-mix(in srgb, var(--er-accent) 9%, var(--er-surface));
  --er-rule: color-mix(in srgb, var(--er-line) 58%, var(--er-surface));
  --er-green: color-mix(in srgb, teal 64%, var(--er-ink));
  --er-warm: var(--situate-tangerine);
  --er-amber: color-mix(in srgb, var(--er-warm) 38%, var(--er-ink));
  --er-mono: var(--situate-font-mono, ui-monospace, monospace);
  color: var(--er-ink); background: var(--er-paper); font: 15px/1.5 var(--situate-font-body);
  container: er / inline-size; min-width: 0; width: 100%; min-height: 100%; overflow-wrap: anywhere;
}
.er *, .er *::before, .er *::after { box-sizing: border-box }
.er :where(h1,h2,h3,h4,p,ol,ul,dl,dd,pre,blockquote,fieldset) { margin: 0 }
.er :where(button,textarea,input) { color: inherit; font: inherit }
.er :where(button) { background: none; border: 0; padding: 0; text-align: inherit; cursor: pointer }
.er button:disabled { opacity: .6; cursor: default }
.er :is(button,summary,textarea,input,select):focus-visible { outline: 3px solid var(--situate-cobalt); outline-offset: 3px }
.er .er-wrap { max-width: 1080px; margin-inline: auto; padding: 20px clamp(14px, 3.5cqi, 36px) 42px }
.er .er-head, .er .er-nav, .er .er-nav button, .er .er-buttons { display: flex; flex-wrap: wrap; align-items: center; gap: 10px }
.er .er-head h1 { font-size: 19px; line-height: 1.2; letter-spacing: -.035em; font-weight: 720 }
.er .er-head .er-meta { display: flex; flex-wrap: wrap; gap: 12px; margin-left: auto; align-items: center; font-weight: 500 }
.er .er-clock { font: 600 13px/1.3 var(--er-mono); color: var(--er-ink); border-left: 1px solid var(--er-line); padding-left: 12px }
.er .er-gear { display: grid; place-items: center; width: 36px; height: 36px; border-radius: 9px; color: var(--er-muted) }
.er .er-gear svg { width: 19px; height: 19px }
.er .er-gear:hover, .er .er-gear[aria-pressed=true] { color: var(--er-accent); background: var(--er-tint) }
.er .er-nav { margin: 16px 0 24px; gap: 4px clamp(12px, 2.4cqi, 30px); border-bottom: 1px solid var(--er-line) }
.er .er-nav button { flex-wrap: nowrap; gap: 7px; color: var(--er-muted); min-height: 42px; font-size: 14px; font-weight: 600; padding-block: 8px; border-bottom: 2px solid transparent; margin-bottom: -1px }
.er .er-nav button svg { width: 17px; height: 17px; flex-shrink: 0 }
.er .er-nav button span { padding: 2px 6px; border-radius: 6px; background: var(--er-tint); color: var(--er-accent); font: 600 12px/1.2 var(--er-mono) }
.er .er-nav button:hover { color: var(--er-ink) }
.er .er-nav button[aria-current] { border-color: currentColor; color: var(--er-accent) }
.er .er-content:focus { outline: none }
.er .er-title { font-size: clamp(24px, 3.5cqi, 30px); font-weight: 700; line-height: 1.18; letter-spacing: -.04em; text-wrap: balance }
.er .er-meta { font-size: 13px; color: var(--er-muted) }
.er .er-panel { border: 1px solid var(--er-rule); border-radius: 14px; padding: clamp(14px, 2.5cqi, 24px); background: var(--er-surface); min-width: 0; box-shadow: 0 2px 1px color-mix(in srgb, var(--er-ink) 3%, transparent) }
.er .er-stack { display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 16px; min-width: 0 }
.er :is(.er-action,.er-secondary,.er-link) { font-weight: 650; font-size: 14px; width: fit-content; max-width: 100%; line-height: 1.4; color: var(--er-accent) }
.er :is(.er-action,.er-secondary) { border-radius: 9px; min-height: 40px; padding: 8px 15px; border: 1px solid var(--situate-control-line); background: var(--er-surface); color: var(--er-ink) }
.er .er-action, .er .er-secondary[aria-pressed=true] { border-color: var(--er-accent); background: var(--er-accent); color: var(--er-surface); box-shadow: inset 0 -2px color-mix(in srgb, var(--er-ink) 16%, transparent) }
.er .er-action:enabled:hover { background: color-mix(in srgb, var(--er-accent) 80%, var(--er-ink)) }
.er .er-secondary:enabled:hover { border-color: var(--er-accent); color: var(--er-accent) }
.er .er-link:hover { text-decoration: underline; text-underline-offset: 3px }
.er .er-evidence { display: grid; gap: 14px; color: var(--er-muted); font-size: 14px }
.er .er-evidence > div { padding-left: 14px; border-left: 3px solid var(--er-tint) }
.er .er-evidence strong { color: var(--er-ink) }
.er .er-routine { max-width: 70ch; margin: 36px auto; padding: clamp(16px, 4cqi, 36px) }
.er .er-routine form p { font-size: clamp(16px, 2.4cqi, 18px); line-height: 1.8 }
.er .er-routine form strong { color: var(--er-accent); font-family: var(--er-mono) }
.er .er-routine input { width: 5em }
.er .er-routine input, .er .er-routine select { font: inherit; color: inherit; max-width: 100%; padding-inline: 8px; border-radius: 8px; background: var(--er-surface); border: 1px solid var(--situate-control-line) }
.er .er-routine .er-buttons { gap: 12px 16px }
.er .er-routine details { margin-top: 12px; border-top: 1px solid var(--er-rule); color: var(--er-muted) }
.er .er-routine summary { cursor: pointer; font-weight: 600; padding-top: 16px }
.er .er-routine details p, .er .er-routine details button { margin-top: 12px }
@container er (min-width: 940px) {
  .er .er-wrap { display: grid; grid-template-columns: auto auto minmax(0, 1fr) auto auto; align-items: center; column-gap: 10px }
  .er .er-head { display: contents }
  .er .er-head h1 { grid-column: 2; grid-row: 1 }
  .er .er-head .er-meta { grid-column: 4; grid-row: 1 }
  .er .er-gear { grid-column: 5; grid-row: 1 }
  .er .er-nav { grid-row: 1; grid-column: 3; justify-content: center; margin: 0; gap: 22px; border-bottom: none }
  .er .er-content { grid-column: 1/-1; margin-top: 17px; border-top: 1px solid var(--er-line); padding-top: 26px }
}
@container er (max-width: 610px) {
  .er .er-wrap { padding-top: 12px }
  .er .er-mark { width: 29px; height: 29px }
  .er .er-head h1 { flex: 1 1 calc(100% - 88px); font-size: 17px }
  .er .er-gear { order: 1 }
  .er .er-head .er-meta { order: 2; margin-left: 0; gap: 8px; font-size: 12px }
  .er .er-clock { padding-left: 8px; font-size: 12px }
  .er .er-nav { margin-block: 8px 18px; justify-content: space-between; gap: 4px }
  .er .er-nav button { gap: 4px; font-size: 13px; min-height: 40px }
  .er .er-nav button svg { display: none }
  .er .er-routine { margin-top: 16px }
}
`;
