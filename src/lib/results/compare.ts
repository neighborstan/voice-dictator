type Fragment = { text: string; changed: boolean };

// Keep punctuation and whitespace attached to the dictated words. The preview
// must concatenate to the exact original, including blank lines and tabs.
function words(text: string): string[] {
  return text.match(/^\s+|\S+\s*/gu) ?? [];
}

function append(parts: Fragment[], text: string, changed: boolean) {
  if (!text) return;
  const previous = parts.at(-1);
  if (previous?.changed === changed) previous.text += text;
  else parts.push({ text, changed });
}

export function compareText(original: string, edited: string) {
  const left = words(original);
  const right = words(edited);
  const result = { original: [] as Fragment[], edited: [] as Fragment[] };
  let start = 0;
  let endA = left.length;
  let endB = right.length;
  while (start < endA && left[start] === right[start]) start++;
  while (start < endA && start < endB && left[endA - 1] === right[endB - 1]) {
    endA--;
    endB--;
  }

  const prefix = left.slice(0, start).join("");
  append(result.original, prefix, false);
  append(result.edited, prefix, false);

  // Longest common subsequence of words. Bound the scratch space to 8 MiB
  // even when a service returns substantially more text than expected.
  const width = endB - start + 1;
  const cells = (endA - start + 1) * width;
  if (cells <= 4_194_304) {
    const lengths = new Uint16Array(cells);
    for (let a = endA - 1; a >= start; a--) {
      for (let b = endB - 1; b >= start; b--) {
        const i = (a - start) * width + b - start;
        lengths[i] = left[a] === right[b]
          ? lengths[i + width + 1] + 1
          : Math.max(lengths[i + 1], lengths[i + width]);
      }
    }

    let a = start;
    let b = start;
    while (a < endA || b < endB) {
      const i = (a - start) * width + b - start;
      if (a < endA && b < endB && left[a] === right[b]) {
        append(result.original, left[a++], false);
        append(result.edited, right[b++], false);
      } else if (b === endB || (a < endA && lengths[i + width] >= lengths[i + 1])) {
        append(result.original, left[a++], true);
      } else {
        append(result.edited, right[b++], true);
      }
    }
  } else {
    append(result.original, left.slice(start, endA).join(""), true);
    append(result.edited, right.slice(start, endB).join(""), true);
  }

  const suffix = left.slice(endA).join("");
  append(result.original, suffix, false);
  append(result.edited, suffix, false);
  return result;
}
