<script module lang="ts">
  function bell(x: number, center: number, width: number) {
    return Math.exp(-(((x - center) / width) ** 2));
  }

  const bars = Array.from({ length: 49 }, (_, index) => {
    const d = Math.abs(index - 24);
    const height = 5 + 104 * bell(d, 0, 2.4) + 68 * bell(d, 6.1, 2.15)
      + 36 * bell(d, 12, 2.1) + 12 * bell(d, 18, 1.9);
    return { x: 200 + (index - 24) * 7.5 - 2.1, height, opacity: .97 - .75 * (d / 24) ** 2 };
  });
</script>

<script lang="ts">
  const gradient = $props.id();
</script>

<svg aria-hidden="true" focusable="false" width="100%" height="100%" viewBox="0 0 400 180">
  <defs>
    <linearGradient id={gradient}>
      <stop stop-color="light-dark(#267c9c, #73dcf5)" />
      <stop offset="0.5" stop-color="light-dark(#346aab, #86bffa)" />
      <stop offset="1" stop-color="light-dark(#6459b1, #b7aeff)" />
    </linearGradient>
  </defs>
  <g fill={`url(#${gradient})`}>
    {#each bars as bar}
      <rect x={bar.x} y={90 - bar.height / 2} width="4.2" height={bar.height} rx="2.1" opacity={bar.opacity} />
    {/each}
  </g>
</svg>

<style>
  svg { display: block; }
</style>
