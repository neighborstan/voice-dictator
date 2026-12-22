<script lang="ts">
  import { untrack } from "svelte";
  import { session } from "$lib/app";

  const count = 117;
  const gradient = $props.id();
  let levels = $state.raw<number[]>(Array(count).fill(0));
  let lastFrame = -1;

  // Keep only a few seconds of display levels. The microphone stream stays in Rust.
  $effect(() => {
    if ($session.stage !== "recording") return;
    const step = matchMedia("(prefers-reduced-motion: reduce)").matches ? 180 : 32;
    const frame = Math.floor($session.elapsed_ms / step);
    if (frame === lastFrame) return;

    const history = untrack(() => levels);
    const previous = history[count - 1];
    const current = Math.sqrt(Math.min(1, Math.max(0, $session.level)));
    const steps = lastFrame < 0 ? 1 : Math.max(1, Math.min(count, frame - lastFrame));
    levels = history.slice(steps).concat(
      Array.from({ length: steps }, (_, i) => previous + (current - previous) * (i + 1) / steps)
    );
    lastFrame = frame;
  });
</script>

<svg aria-hidden="true" focusable="false" width="100%" height="100%" viewBox="0 0 1000 118" preserveAspectRatio="none">
  <defs>
    <linearGradient id={gradient}>
      <stop stop-color="var(--start)" />
      <stop offset=".25" stop-color="var(--mid)" />
      <stop offset=".5" stop-color="var(--peak)" />
      <stop offset=".75" stop-color="var(--mid)" />
      <stop offset="1" stop-color="var(--start)" />
    </linearGradient>
  </defs>
  <g fill={`url(#${gradient})`}>
    {#each levels as level, index}
      {@const height = 3 + level * 100}
      <rect x={index * 1000 / count + 2} y={59 - height / 2} width="4.5" height={height} rx="2.25" />
    {/each}
  </g>
</svg>

<style>
  svg {
    display: block;
    --start: light-dark(#465c99, #8dace7);
    --mid: light-dark(#327da0, #65dcff);
    --peak: light-dark(#086387, #c0f5ff);
  }
</style>
