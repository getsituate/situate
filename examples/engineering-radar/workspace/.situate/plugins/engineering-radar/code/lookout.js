export function lookout(h) {
  const path = (fill, d) => h("path", { fill, d });
  const trees = (fill, positions) =>
    h(
      "g",
      { fill },
      positions.map(([x, y, size]) =>
        h("path", {
          transform: `translate(${x} ${y}) scale(${size})`,
          d: "M0 0v-3h-4v-1h1v-2h1v-1h-1v-1h1v-2h1v-3h1v-3h1v3h1v3h1v2h1v1H3v1h1v2h1v1H1v3Z",
        }),
      ),
    );
  const ink = "var(--er-ink)";
  const light = "var(--situate-note)";
  const peach = "var(--situate-peach)";
  const violet = "var(--er-accent)";
  return h(
    "svg",
    {
      class: "er-lookout",
      viewBox: "0 0 160 66",
      preserveAspectRatio: "xMaxYMax meet",
      "aria-hidden": "true",
      "shape-rendering": "crispEdges",
    },
    [
      path(
        peach,
        "M53 28v-4h2v-3h2v-2h3v-2h4v-1h6v1h4v2h3v2h2v3h2v4h1v6h-1v4h-2v3H55v-3h-2v-4h-1v-6Z",
      ),
      path(light, "M56 29v-4h2v-3h3v-2h4v-1h4v1h4v2h3v3h2v4h1v6H55v-6Z"),
      path(
        "var(--er-warm)",
        "M56 30v-4h2v-3h3v-2h4v-1h4v1h4v2h3v3h2v4ZM56 31h22v2H56ZM57 34h20v1H57Z",
      ),
      path(
        light,
        "M18 21h7v-2h4v-2h8v1h3v2h8v1h9v1H18ZM84 16h6v-2h4v-1h6v1h3v2h5v1H84ZM121 29h15v-2h6v-1h8v1h4v2h6v2h-39ZM40 30h18v1H40ZM76 26h11v1H76Z",
      ),
      path(
        "var(--er-muted)",
        "M86 23h2v1h1v1h1v-1h1v-1h2v1h-2v1h-1v1h-1v-1h-1v-1h-2ZM96 21h2v1h1v-1h2v1h-2v1h-1v-1h-2Z",
      ),
      path(
        "var(--er-ridge)",
        "M0 48H9V45H18V43H26V41H30V39H34V37H39V35H43V37H46V39H50V41H56V42H61V40H66V39H72V37H77V35H81V33H84V32H87V34H91V37H96V39H103V40H118V37H125V35H134V33H140V34H149V31H160V66H0Z",
      ),
      path(
        "var(--er-hill)",
        "M0 48H15V45H23V43H33V44H40V46H48V48H59V49H70V47H78V45H83V43H89V44H93V45H107V47H124V46H139V43H147V40H156V39H160V66H0Z",
      ),
      path("var(--er-lake)", "M0 49H160V66H0Z"),
      path(
        peach,
        "M54 49h26v1H54ZM62 51h14v1H62ZM57 53h15v1H57ZM64 55h5v1h-5ZM67 58h9v1h-9ZM49 51h7v1h-7ZM79 53h4v1h-4Z",
      ),
      trees("var(--er-forest)", [
        [19, 53, 0.8],
        [24, 54, 0.5],
        [28, 54, 0.75],
        [34, 55, 0.5],
        [39, 56, 0.65],
        [45, 57, 0.4],
        [94, 51, 0.55],
        [99, 50, 0.85],
        [103, 49, 0.55],
        [135, 46, 0.65],
        [140, 46, 1.1],
        [145, 46, 0.8],
        [155, 44, 1.25],
      ]),
      path(
        "var(--er-forest)",
        "M0 49H21V51H30V52H38V54H47V55H52V56H55V57H39V59H0ZM79 54H84V52H91V50H98V48H104V46H125V45H144V41H160V66H75V59H92V57H100V55H79Z",
      ),
      h("g", { transform: "translate(108 11)" }, [
        path(
          ink,
          "M0 38h2l4-17h2L4 38h12l-4-17h2l4 17h2v1H0ZM4 34l10-12v3L4 37ZM16 34L6 22v3l10 12Z",
        ),
        path(
          ink,
          "M1 19h18v2H1ZM3 12h14v7H3ZM1 11h2V9h3V8h8v1h3v2h2v1H1ZM10 0h1v9h-1ZM6 3h9v1H6Z",
        ),
        path(violet, "M9 10h8v1H9ZM13 16h3v3h-3Z"),
        path(peach, "M4 13h3v3H4ZM8 13h3v3H8ZM12 13h2v3h-2Z"),
        path(light, "M4 13h3v2H4ZM8 13h2v2H8Z"),
        path("var(--er-warm)", "M9 -2h3v3H9Z"),
      ]),
      trees(ink, [
        [5, 66, 1.3],
        [13, 65, 1.65],
        [22, 66, 1.05],
        [29, 65, 0.8],
        [35, 66, 0.5],
        [103, 58, 0.65],
        [108, 56, 0.85],
        [130, 53, 1.25],
        [136, 55, 0.95],
        [144, 53, 1.7],
        [151, 55, 1.1],
        [158, 50, 2.1],
      ]),
      path(
        ink,
        "M0 58H15V59H23V61H34V62H40V64H52V65H60V66H0ZM65 66V65H73V64H80V63H86V61H93V60H97V58H101V56H106V54H111V51H114V49H119V48H126V47H137V46H149V44H160V66Z",
      ),
      path(
        "var(--er-forest)",
        "M115 53h4v-1h6v1h-3v1h-7ZM109 57h4v1h-4ZM130 55h9v1h-9ZM93 63h7v1h-7Z",
      ),
    ],
  );
}
