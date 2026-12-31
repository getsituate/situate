(() => {
  const example = document.querySelector(".briefing");
  const run = example.querySelector(".briefing-run");
  const back = example.querySelector(".briefing-back");
  const play = example.querySelector(".briefing-play");
  const heading = example.querySelector(".briefing-chat h4");
  const message = example.querySelector(".briefing-message");
  const quotes = message.querySelectorAll("blockquote");
  const motion = matchMedia("(prefers-reduced-motion: reduce)");
  let timer;

  function finish() {
    clearTimeout(timer);
    timer = undefined;
    CSS.highlights?.delete("briefing-tail");
    for (const quote of quotes) quote.classList.remove("unwritten");
    play.textContent = play.dataset.replay;
    play.hidden = motion.matches || !CSS.highlights;
  }

  function write() {
    if (motion.matches || !CSS.highlights) return;
    play.hidden = false;
    play.textContent = play.dataset.skip;
    // Mask only the unread words. Line breaks and the accessible text stay intact.
    const tail = document.createRange();
    tail.selectNodeContents(message);
    CSS.highlights.set("briefing-tail", new Highlight(tail));
    for (const quote of quotes) quote.classList.add("unwritten");
    const lines = [...message.children];
    let index = 0;
    let offset = 0;
    function reveal() {
      if (!offset) lines[index].classList.remove("unwritten");
      const line = lines[index].firstChild;
      const space = line.data.indexOf(" ", offset);
      if (space !== -1) {
        offset = space + 1;
        tail.setStart(line, offset);
        timer = setTimeout(reveal, 55);
      } else {
        tail.setStartAfter(lines[index++]);
        offset = 0;
        if (index === lines.length) finish();
        else timer = setTimeout(reveal, 190);
      }
    }
    reveal();
  }

  run.addEventListener("click", () => {
    example.dataset.panel = "chat";
    const top = parseFloat(
      getComputedStyle(document.documentElement).scrollPaddingTop,
    );
    const box = example.getBoundingClientRect();
    if (box.top < top || box.bottom > innerHeight)
      example.scrollIntoView({
        block: box.height + top > innerHeight ? "start" : "nearest",
      });
    heading.focus({ preventScroll: true });
    write();
  });
  back.addEventListener("click", () => {
    finish();
    example.dataset.panel = "activity";
    run.focus();
  });
  play.addEventListener("click", () => {
    if (timer !== undefined) finish();
    else write();
  });
  motion.addEventListener("change", () => {
    if (motion.matches && document.activeElement === play) back.focus();
    if (motion.matches || timer === undefined) finish();
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) finish();
  });
  finish();
  example.dataset.panel = "activity";
})();
