# Token benchmark: end of Phase 1, 2026-11-30

`b4ai bench --playwright --file bench/sites.txt`: headless Chromium 159, o200k tokenizer, ad blocking on.
Compared with the **real** Playwright MCP (`@playwright/mcp@0.0.86`), counting its `browser_navigate`
response plus the snapshot file it points the agent to. When Playwright's snapshot came back empty
(Amazon, Booking: it snapshots before the page is ready), the agent has to call `browser_snapshot`,
so we did too and counted both.

| page | raw HTML | page text | Playwright MCP | b4ai full | b4ai act | full vs HTML | full vs Playwright | act vs Playwright |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| en.wikipedia.org/wiki/Rust_(programming_language) | 475,789 | 20,163 | 135,733 | 26,850 | 4,406 | 17.7x | 5.1x | 30.8x |
| github.com/login | 19,499 | 66 | 630 | 158 | 161 | 123.4x | 4.0x | 3.9x |
| github.com/rust-lang/rust | 144,060 | 1,461 | 9,100 | 2,478 | 1,582 | 58.1x | 3.7x | 5.8x |
| bbc.com/news | 125,983 | 1,829 | 12,258 | 1,538 | 922 | 81.9x | 8.0x | 13.3x |
| amazon.com | 811,407 | 2,543 | 21,506 | 2,891 | 2,789 | 280.7x | 7.4x | 7.7x |
| stackoverflow.com/questions ¹ | 33,413 | 54 | 411 | 89 | 53 | 375.4x | 4.6x | 7.8x |
| reddit.com/r/rust ¹ | 87,652 | 29 | 296 | 124 | 98 | 706.9x | 2.4x | 3.0x |
| docs.python.org/3/tutorial | 23,488 | 2,191 | 10,662 | 2,651 | 1,725 | 8.9x | 4.0x | 6.2x |
| booking.com | 362,787 | 3,244 | 13,455 | 3,226 | 2,272 | 112.5x | 4.2x | 5.9x |
| developer.mozilla.org/en-US/docs/Web/HTML | 41,927 | 1,605 | 9,751 | 1,071 | 840 | 39.1x | 9.1x | 11.6x |
| **total** | **2,126,005** | **33,185** | **213,802** | **41,076** | **14,848** | **51.8x** | **5.2x** | **14.4x** |

## Summary

- **Against real Playwright MCP:** `act` mode uses **14.4x fewer tokens in total**, and `full` mode **5.2x fewer**.
- **Per page, the picture is smaller:** the median `act` saving is **about 7x** (from 3.0x to 30.8x). The total is pulled up by long articles like Wikipedia.
- **Small pages save the least** (the login page, block pages). Fixed lines like the URL and title are a larger share there, and Playwright's output is already small.
- **Against raw HTML:** about **52x** fewer tokens overall, and up to 280x on Amazon.
- **Diffs aren't counted here.** This benchmark measures one page view, but after every action `b4ai` sends only what changed, which is where long tasks save the most. A whole-task benchmark is still to do.

## What changed since the first run (3.1x vs an a11y approximation)

- Links inside sentences are written inline as `[12]text` instead of on a separate line each.
- `act` mode leaves out links inside running text and says how many it left out.
- Element lines are shorter: `[7] Pricing` for links and `[3] button Search` for everything else, instead of `[7] link "Pricing"`.
- Ads and trackers are blocked, and the filter lists' element rules hide ad and annoyance elements.

## Notes

1. Stack Overflow and Reddit served bot-check pages to both browsers ("Performing security verification", "You've been blocked"). Phase 3 (agent identity) is meant to address this.
2. The two tools run separate browsers, so a page can differ slightly between them (rotating ads, A/B tests).
