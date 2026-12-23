<script module lang="ts">
  const paths: Record<string, string> = {
    paste: "M8 5H5v16h14V5h-3M8 3h8v4H8zM9 13h6m-3-3v6",
    clear: "M5 5l14 14m0-14L5 19",
    connect: "M4 12h16m-6-6 6 6-6 6",
    copy: "M9 9h11v12H9a1 1 0 0 1-1-1V10q0-1 1-1ZM15 5V3H4v12h1",
    warn: "M11 4a1.2 1.2 0 0 1 2 0l9 15a1.1 1.1 0 0 1-1 1.6H3A1.1 1.1 0 0 1 2 19ZM12 9v5m0 3h.01",
    highlight: "m14 4 6 6M4 20l5-1L21 7l-4-4L5 15Zm1-5 4 4M13 21h8",
    circledX: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM9 9l6 6m-6 0 6-6",
    lock: "M6 10h12q2 0 2 2v7q0 2-2 2H6q-2 0-2-2v-7q0-2 2-2Zm2 0V7a4 4 0 1 1 8 0v3M12 14v3",
    more: "M7 10l5 5 5-5",
    box: "M4 4h16v16H4Z",
    min: "M4 12h16",
    shrink: "M5 8h11v11H5ZM9 5V4h11v11h-1",
    files: "M9 7V3h8l4 4v10h-3M4 7h8l4 4v10H4ZM12 7v4h4",
    write: "m14 5 5 5m-2-8 5 5L8 21H3v-5ZM3 16l5 5",
    download: "M4 16v4h16v-4M7 10l5 5 5-5M12 3v12",
    pencil: "M15 5l4 4M4 20l5-1L21 7a2 2 0 0 0 0-3l-1-1a2 2 0 0 0-3 0L5 15z",
    reset: "M4 4v6h6M4 10a8.6 8.6 0 1 1 1.7 8",
    info: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 11v5m0-9v.3",
    sun: "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M4.93 4.93l1.42 1.42m11.3 11.3 1.42 1.42M2 12h2m16 0h2M4.93 19.07l1.42-1.42m11.3-11.3 1.42-1.42",
    moon: "M20.9 13.4A9.1 9.1 0 0 1 10.6 3.1a9.1 9.1 0 1 0 10.3 10.3Z",
    paint: "M12 3a9 9 0 1 0 0 18c1.7 0 2.8-1 2.1-2.7-.7-1.6-.4-2.9 2.1-2.9H18a3.5 3.5 0 0 0 3-3.8A9 9 0 0 0 12 3ZM7 11h.3M10 7.6h.3M15 8h.3M17.4 11.4h.3",
    select: "M8 3H5a2 2 0 0 0-2 2v3m13-5h3a2 2 0 0 1 2 2v3m0 8v3a2 2 0 0 1-2 2h-3M8 21H5a2 2 0 0 1-2-2v-3M8 8h8m-4 0v8m-2 0h4",
    cloud: "M8 18H6a4 4 0 1 1 .8-8A6 6 0 0 1 18 9a4.5 4.5 0 1 1-.2 9H16m-4 2v-9m-3 3 3-3 3 3",
    x: "M6 6l12 12M6 18 18 6",
    split: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM12 4v16",
    mic: "M9 5a3 3 0 0 1 6 0v7a3 3 0 1 1-6 0ZM5 10v2a7 7 0 0 0 14 0v-2M12 19v3",
    wave: "M3 9v6m4-10v14m5-17v20m5-16v12m4-9v6",
    sliders: "M3 7h3m5 0h10M3 17h10m5 0h3M6 7a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0M13 17a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0",
    lang: "M3 5h12M9 2v3M5 8q2 6 7 8M13 5Q12 13 3 18M13 21l4.5-11L22 21m-7.5-3.5h6",
    bell: "M5 10a7 7 0 1 1 14 0c0 3 1 5 2 7H3c1-2 2-4 2-7m5 10q2 3 4 0",
    signin: "M14 4h5a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-5M3 12h12m-5-5 5 5-5 5",
    sparkle: "M10 3c1 6 2 8 8 9-6 1-7 3-8 9-1-6-2-8-8-9 6-1 7-3 8-9Zm9-1v6m-3-3h6m-3 12v4m-2-2h4",
    down: "m6 9 6 6 6-6",
    right: "m9 6 6 6-6 6",
    back: "M20 12H4m7-7-7 7 7 7",
    checked: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Zm-13 0 3 3 5-6",
    check: "m4 12 5 5L20 6",
    timer: "M20 14a8 8 0 1 1-16 0 8 8 0 0 1 16 0ZM9 2h6m-3 0v3m6 3 2-2m-8 8 3-4",
    keyboard: "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2ZM6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15h8",
    gear: "M10 2h4l.7 2.6 2.1 1.2L19.5 5l2 3.5-2 2V13l2 2.4-2 3.6-2.7-.8-2.1 1.2L14 22h-4l-.7-2.6-2.1-1.2-2.7.8-2-3.6 2-2.4v-2.5l-2-2 2-3.5 2.7.8 2.1-1.2L10 2Zm5.3 10a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 1 1 6.6 0Z",
    spin: "M21 12a9 9 0 1 1-9-9",
    chip: "M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3",
    key: "M21 8a6 6 0 0 1-8 5.7L10 17H7v3H3v-4l6.3-6.3A6 6 0 1 1 21 8Zm-4-2h.1",
    mouse: "M5 9a7 7 0 1 1 14 0v6a7 7 0 1 1-14 0ZM12 6v4",
    outline: "M8 3h7l5 5v11q0 2-2 2H6q-2 0-2-2V5q0-2 2-2h2Zm7 0v6h5M8 13h8m-8 4h6",
    stop: "M5 5h14v14H5Z",
    open: "M3 4h18v16H3ZM3 9h18M9 9v11",
    cancel: "M6 6l12 12M6 18 18 6",
    settings: "M10 2h4l.7 2.6 2.1 1.2L19.5 5l2 3.5-2 2V13l2 2.4-2 3.6-2.7-.8-2.1 1.2L14 22h-4l-.7-2.6-2.1-1.2L4.5 19l-2-3.6 2-2.4v-2.5l-2-2L4.5 5l2.7.8 2.1-1.2L10 2Zm5.3 10a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 1 1 6.6 0Z",
    quit: "M12 2v10M6.2 5.3a9 9 0 1 0 11.6 0",
    transcript: "M4 5h16M4 10h11M4 15h16M4 20h8",
    edit: "m15 5 4 4m-1-6a2 2 0 0 1 3 3L8 19l-5 1 1-5ZM13 20h8",
    success: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM8 12l3 3 5-6",
    file: "M6 3h8l5 5v13H5V3h1m8 0v6h5M8 13h8m-8 4h6",
    alert: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 7v6m0 4h.01",
    play: "M6 4l14 8-14 8Z",
    pause: "M8 5v14m8-14v14",
    restart: "M3 4v6h6M3 10a9 9 0 1 1 2.5 8",
  };
</script>

<script lang="ts">
  let { name, size = 18, class: className = "" }: {
    name: string;
    size?: number;
    class?: string;
  } = $props();
</script>

<svg
  aria-hidden="true"
  focusable="false"
  class={`vd-symbol ${className}`}
  data-glyph={name}
  width={size}
  height={size}
  viewBox="0 0 24 24"
  stroke="currentColor"
  stroke-width="1.85"
  stroke-linecap="round"
  stroke-linejoin="round"
  fill={name === "stop" ? "currentColor" : "none"}
>
  <path d={paths[name] ?? paths.info} />
</svg>
