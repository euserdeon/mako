# Sonari ad blocker

## What it is for

The user asked for a blocker "like Brave's, not just a simple list": one that takes away a lot and
stays light. Sonari already kept trackers out, with EasyPrivacy, for the Privacy Report.

## Goals

- Stop requests for ads before they leave the computer, and hide the places they leave empty.
- Deal with websites that need a script: video ads, and walls that ask to turn the blocker off.
- Not break pages: neutral stand-ins, the lists' own exceptions, and one website let through in a click.
- Cost next to nothing: no process of its own, no work in pages the lists say nothing of.
- Keep the lists fresh without the user, and without fetching code.

## Not goals

- Everything Brave does. There is no CNAME uncloaking, and 566 filters written as regular
  expressions are left out, as the engine has little room for them.
- A promise about any one website. YouTube in particular changes often.
- Lists chosen by the user, or an element picker.

## Approaches

1. **Brave's `adblock` crate**, answering each request in Sonari. Every request of every page would
   wait for the app's own thread. Not taken.
2. **uBlock Origin itself as an extension.** It is Manifest V2, which the engine is dropping, and
   has a background page that stays in memory. Not taken.
3. **The engine's own rules, made from the lists** (taken). An unpacked extension with no service
   worker holds static `declarativeNetRequest` rules and one stylesheet. What the lists say of single
   websites stays out of the extension: Sonari looks the website up and gives the page only that.

## How it works

| Part | Where |
| --- | --- |
| Reads the lists, makes the engine's rules, tells a tracker from an ad | `shell-core/src/sonari/{lists,trackers}.rs` |
| Makes the stylesheet, and the table of what single websites need | `shell-core/src/sonari/looks.rs` |
| The lists as shipped, and renewing them | `platform-windows/src/sonari/block_lists.rs`, `blocklists/` |
| Writes the extension and the tables, on a worker | `platform-windows/src/sonari/guard.rs` |
| Gives each page and frame its script before its own run | `platform-windows/src/sonari/page_looks.rs` |

- **A page** is given its script on `NavigationStarting`. **A frame of another website** is born
  waiting for the debugger, given its own, and let go.
- **Private windows** run no extension: Sonari answers their requests with the same lists, and stops
  frames as they set off. Marks on links stay there.
- **The count** comes from the engine's own log, so nothing is told that was not stopped. A stand-in
  script asks for an address that is always stopped, to say what it stood in for.
- **Renewing:** each list is asked for as often as it says it changes, once a day at most. As new
  rules can cut requests on their way, they are put to use after five minutes with nobody at the
  computer, or as Sonari starts once they have waited three days. A list that lost its title or half
  its size is not taken.

- **Windows:** those of one Sonari share the lists, the table and the thread that looks after the
  lists. A tab that goes to another window takes its count along, and is given its scripts from there.

## What it costs

Measured on 22 December 2026, in one computer, against no blocker at all:

| | Without | With |
| --- | --- | --- |
| Test page of 300 requests, 75 to trackers | 294 ms | 256 ms |
| Test page of 12,000 elements and nothing to block | 129 ms | 145 ms |
| Memory of the whole of Sonari on `example.com` | 202 MB | 223 MB |
| The same on `g1.globo.com` | 692 MB | 380 MB |
| The same on `uol.com.br` | 578 MB | 425 MB |

Hiding by "whatever stands after something" (`#a ~ *`), with no id or class to know it by, took more
time than the other 14,000 selectors together. The 15 of that kind are left out of the sheet for
every page.

## Settings and words

*Settings → Privacy → Block ads* is beside *Prevent cross-site tracking*; each works without the
other. One website is let through by the page menu, for both. The shield's popover has a line with
the ad requests stopped. The Privacy Report stays about trackers alone, as Safari's.
