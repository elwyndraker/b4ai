# Benchmark: b4ai vs Obscura vs Playwright MCP, 2026-12-03

```
b4ai bench --playwright --obscura <path>/obscura --file bench/sites.txt
```

- b4ai: Chrome headless shell 159.0.8154.6, ad blocking on.
- Obscura v0.2.8, official `obscura-x86_64-linux.tar.gz` release (rendering on, stealth off), checksum
  checked against the release's `SHA256SUMS`. Driven through `obscura mcp` like an agent would: `browser_navigate`
  (default wait: `load`), then `browser_snapshot`.
- Playwright MCP `@playwright/mcp@0.0.86`.
- Machine: Linux, 12 cores, 16 GB RAM, home internet. One run of 10 sites, then two more runs of the 6 sites both
  browsers loaded properly.
- Seconds = from asking to navigate until the browser says the page is ready. b4ai's include its own ready detection
  (network, DOM changes, timers), so b4ai waits longer by design before it answers.
- Memory = PSS (shared memory split fairly between processes), summed over each browser's processes, sampled after
  every page; the peak is shown.

## All 10 sites

| page | b4ai s | Obscura s | Playwright s | b4ai act | b4ai full | Obscura snapshot (default 4,000 chars) | Obscura snapshot (whole page) |
|---|---:|---:|---:|---:|---:|---:|---:|
| en.wikipedia.org/wiki/Rust_(programming_language) | 4.15 | 3.02 | 1.64 | 4,487 | 27,007 | 1,596 ¹ | 47,033 |
| github.com/login | 2.67 | 3.26 | 1.69 | 161 | 158 | 304 | 304 |
| github.com/rust-lang/rust | 3.53 | 5.18 | 0.85 | 1,573 | 2,495 | 1,555 | 3,199 |
| bbc.com/news | 6.41 | 7.09 | 6.16 | 892 | 1,499 | 1,257 | 4,238 |
| amazon.com | 6.98 | 0.41 ² | 4.87 | 1,411 | 2,126 | 22 ² | 22 ² |
| stackoverflow.com/questions | 12.05 | 0.33 ² | 0.32 | 53 | 89 | 28 ² | 128 ² |
| reddit.com/r/rust | — | error ³ | — | 99 | 125 | — | — |
| docs.python.org/3/tutorial | 2.88 | 0.65 | 0.50 | 1,725 | 2,651 | 1,595 | 5,295 |
| booking.com | 14.32 | 0.55 ² | 4.49 | 2,362 | 3,275 | 22 ² | 22 ² |
| developer.mozilla.org/en-US/docs/Web/HTML | 4.83 | 1.95 | 2.11 | 840 | 1,071 | 1,458 | 7,861 |

Peak memory over the 10-site run: **b4ai 491 MB**, **Obscura 535 MB**, Playwright MCP (Node.js + Chromium) 784 MB.

1. Obscura's default snapshot stops at 4,000 characters, so on long pages most of the page is missing.
2. **Not a real page.** Amazon came back blank, Booking showed "JavaScript is disabled … verify that you're not a
   robot", and Stack Overflow showed Cloudflare's "Performing security verification". The low times are for those
   screens, not the sites. (b4ai also got Stack Overflow's check page, as in earlier runs.)
3. `navigation exceeded 30000ms deadline`.

## The 6 sites both browsers loaded properly (two more runs)

| | run 2 | run 3 |
|---|---:|---:|
| b4ai, total seconds | 22.03 | 18.86 |
| Obscura, total seconds | 21.05 | 17.96 |
| b4ai peak memory | 347 MB | 347 MB |
| Obscura peak memory | 261 MB | 258 MB |

Per page (run 3): Obscura was faster on the simple pages (Python docs 0.47 s vs 2.16 s, MDN 1.68 s vs 3.94 s) and
slower on the script-heavy ones (GitHub 5.36 s vs 4.83 s, GitHub login 4.10 s vs 2.98 s, Wikipedia 2.58 s vs
1.98 s).

Tokens on these 6 pages: b4ai `act` 9,675, b4ai `full` 34,878, Obscura whole page 67,930 (**1.9x more than b4ai full**),
Obscura default 7,794 (smaller than b4ai `act`, but because it cuts pages off at 4,000 characters).

Obscura on its own, one page, `obscura fetch` (peak memory of the process): Booking 72 MB, Stack Overflow 171 MB.

## Summary

- **On real sites, Obscura is not clearly faster than b4ai.** On the 6 pages both loaded, the totals are within 5%.
  Its published "51 ms vs ~500 ms" numbers are for simple test pages; on real sites most of the time is spent
  waiting for the network, which no engine can skip.
- **Obscura is much faster on simple pages** (docs, articles): 0.5 s where b4ai takes about 2 s. Playwright MCP, on
  the same Chromium as b4ai, also takes about 0.5 s there, so **most of that gap is b4ai's own waiting, not Chromium.**
- **b4ai's waiting also caused its slowest pages:** Booking 14.3 s and Stack Overflow 12.1 s, close to the 15-second
  limit, because those pages never go quiet.
- **Memory:** Obscura used about 25% less than b4ai over a short session (about 260 MB vs 347 MB), and about 70–170 MB
  for a single page. Over the longer 10-site session it grew to 535 MB, more than b4ai.
- **Site coverage:** Obscura failed on 4 of 10 sites (blank page, two bot checks, one timeout). b4ai, on real Chromium,
  loaded all but Stack Overflow's and Reddit's bot checks.
- **Tokens:** for the whole page, b4ai `full` uses 1.9x fewer tokens than Obscura's snapshot.

## After the ready-detection fix (same day)

What changed in `b4ai-chromium`:
- Requests that cannot change the page's text no longer hold it up: images, fonts, beacons/pings, reports,
  prefetches (`Sec-Purpose: prefetch`), and `blob:`/`data:` URLs, which are read from memory.
- A finished request is cleared from whichever session reports it. A frame from another site is started by its
  parent but reported finished by the frame itself, so it used to look "in flight" until the 10-second cut-off.
  This is what made Stack Overflow's Cloudflare check take 12 s.
- New rule: once the document has been read in and its content has not changed for 2 s, the page is ready even
  with requests still open, but never before 3 s, so a spinner waiting for slow data is not mistaken for the page.
- Test: `ready_detection_is_quick_but_complete` (a hanging image, prefetch, beacon, cross-site frame and blob
  worker are not waited for; a fetch that fills in the page is; a page with a request that never answers is ready
  after about 3 s instead of 10). It took 10.1 s before the fix.

Old and new builds run alternately, 3 times each, on `bench/sites.txt`. Median seconds per page:

| page | before | after | Obscura | b4ai full tokens, before → after |
|---|---:|---:|---:|---|
| en.wikipedia.org/wiki/Rust_(programming_language) | 2.60 | **2.08** | 2.96 | 27,007 → 27,007 |
| github.com/login | 2.42 | 2.53 | 3.91 | 158 → 158 |
| github.com/rust-lang/rust | 4.13 | **2.56** | 4.76 | 2,495 → 2,495 |
| bbc.com/news | 3.32 | **2.56** | 3.35 | 1,487 → 1,487 |
| stackoverflow.com/questions | 12.60 | **3.50** | 0.38 ¹ | 91 → 91 |
| docs.python.org/3/tutorial | 2.85 | **2.50** | 2.63 | 2,651 → 2,651 |
| booking.com | 10.99 | 10.01 | 0.49 ¹ | 3,286 → 3,163 |
| developer.mozilla.org/en-US/docs/Web/HTML | 4.86 | **3.24** | 2.19 | 1,071 → 1,071 |
| **total (8 pages)** | **43.77** | **28.98** | 20.68 ¹ | |

Amazon (b4ai loaded it in every run; Obscura timed out in some runs, so no paired time) and Reddit (Obscura timed out)
are left out of the totals.

1. Obscura's times on Stack Overflow and Booking are for bot-check pages, not the sites.

- **34% faster overall** (43.8 s → 29.0 s), with **the same content**: token counts are identical on every page
  that doesn't change between visits.
- **On the 6 pages both browsers load properly, b4ai is now faster than Obscura:** 15.5 s vs 19.8 s (was 20.2 s).
- **Booking is still about 10 s.** It redirects and keeps building its page for 7–9 s, and waiting for that is
  correct; Playwright answers sooner but its Booking snapshot sometimes comes back empty.
