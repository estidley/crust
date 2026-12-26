# Changes

## v0.1.12

- Pages can use Encrypted Media Extensions with PlayReady, which comes with Windows.
  `navigator.requestMediaKeySystemAccess`, `MediaKeys`, `MediaKeySession` and
  `HTMLMediaElement.setMediaKeys` are there for the PlayReady key systems.
- A session asks PlayReady for a license request and fires a `message` event with it, and
  `update` gives PlayReady the license server's answer. Key statuses come from PlayReady.
- When pieces added to a `SourceBuffer` hold a `pssh` box that wasn't seen before, the video
  gets an `encrypted` event with it.
- Protected video doesn't play yet: the keys aren't given to the media engine, so protected
  samples aren't decrypted. Unprotected playback is unchanged.

## v0.1.11

- `CrustSetup.exe` is back, now for the all-Rust browser. It installs Crust for the current user in
  `%LOCALAPPDATA%\Programs\Crust`, adds Desktop and Start Menu shortcuts, lists Crust in Windows'
  installed apps with an uninstaller (`setup.exe`), and can check GitHub Releases for updates
  (`setup.exe --update`). `crust-native.exe` is still there for anyone who wants nothing installed.
- `document.createElement` is the engine's own again: it notes a `<base>` and starts custom elements
  itself, instead of through a wrapper.
- Adding text with `+=` lengthens the string itself when the result replaces it and nothing else
  holds it, and short Latin-1 strings use the allocation of one just dropped again.
- Sorting a plain array without a comparator makes the text of each element once, and a comparator
  that only subtracts one numeric property of its arguments reads that property once for each element.
- Regular expressions no longer scan a whole Latin-1 text to see whether it is ASCII before every
  match. On a heavy script test, the regular expression part took about 280 ms instead of about
  10,700 ms.
- Scripts are read and compiled with less waiting: scripts inside pages are read on helper threads,
  what sites send is kept and known scripts are read ahead, and the machine code for loops is written
  on another thread.
- Pages find patterns in text faster, collect garbage with fewer trips to memory, and prepare the
  hinting of a font only when a letter needs it.

## v0.1.10

- What a promise waits for goes on after each listener of a click, a key or a database event, as in
  other browsers. Before, it had to wait for the last listener.
- Functions that WebAssembly exports are called after their number in the module.
- Scripts call the most used functions for text, numbers, lists, maps and page elements the short way,
  which only `Math` had. A call that does little takes half the time. Whole numbers become text faster.
- Joining text with `+` runs straight from compiled code and takes about two thirds of the time.
- Scripts remember where the properties of page elements are, such as `className` and `textContent`.
  Before, they searched up to five levels for them each time.
- Scripts put nodes into the page without going through JavaScript wrappers around `appendChild`
  and the other ways of putting nodes in. Scripts that scripts add still run. The dom part of the
  script test takes 8 ms instead of 11.

## v0.1.9

- YouTube's memory no longer grows while its page just sits there. Crust told pages that things inside
  a hidden part were in view, so YouTube went on loading comments that nobody could see: 15 to 20 MB
  more each second in most visits, and no time left for its icons.
- Pages at rest take less work. Timers that change nothing no longer make a page paint, animations that
  only turn, move or fade something no longer lay out the whole page, and on pages that take long to
  paint they run at about 60 frames a second instead of taking all the time there is.
- Pages that always have something to do clean up their memory every 10 seconds.
- The window no longer lays itself out each time it looks after the page in it.

## v0.1.8

- YouTube gets the full speed of the connection. Pages get what they load while the rest is still on
  its way (`ReadableStream`). Before, they got it all at the end, and YouTube took the connection for
  much slower than it is. What a page no longer wants is stopped.
- HDR videos play in the same version as in Chrome. YouTube took Crust for a television with HDR and
  sent less detail.
- A page with a video or a frame in it does less while nothing happens. Each picture of the video made
  the page compare the places of all its parts. YouTube still keeps about one core busy, because its
  hidden spinner makes the whole page paint again and again.
- YouTube's icons and its "Join" button show. Pages hear how much time is really left when they ask
  for a quiet moment, and buttons that ask for no width are as wide as their text.
- If the picture of a video stands still while its clock goes on, it gets going again.
- Pages clean up their memory when they have been quiet for a moment, not in every short gap while
  they load.

## v0.1.7

- Pages appear before all of their scripts have run. Only scripts in the head hold up the first
  picture, like in Chrome. YouTube's first picture came after 1.5 seconds instead of 4 to 7.
- Scripts run in the order of browsers: `defer` and modules after the page is there, `async` when
  they arrive, and one late script no longer holds up the ones that don't have to wait for it.
  Scripts with `nomodule`, meant for browsers from before 2018, are left out.
- Large scripts are read on other processor cores, while the page goes on.
- `new` on a class is cheaper: constructors that don't need a scope of their own don't get one.

## v0.1.6

- Headers and side bars with `position: sticky` stay in view while the page scrolls, also inside
  boxes that scroll on their own.
- What a page waits for (answers from the network, timers of videos, new sizes) reaches its scripts
  without being read as source code first, and without a walk through the whole page each time.
- `JSON.parse` and `JSON.stringify` work directly on the text. Before, JSON was run like a program.
- Files and pieces of video get to scripts without a turn of a loop for each byte.
- Loops over lists, maps and sets, `...list` and `[a, b] = list` make no extra object for each value.

## v0.1.5

- Pages scroll at once, even while their scripts are busy. The window moves the picture itself and
  the page follows.
- Pages have a scrollbar like Chrome's, light or dark like the page. Its thumb can be dragged.
- Space, the arrow keys, Page Up, Page Down, Home and End scroll pages, without a click first.
- YouTube scrolls all the way down, so comments and more videos load. The height of pages that put
  everything in one floating box, or that use `overflow-x: hidden`, was wrong.
- Busy scripts let the picture through many times a second. Before, all of them had to finish first,
  which could take seconds.
- One notch of the wheel scrolls as far as in Chrome, and scripts hear the right direction.
- Links to a part of a page open there.

Known problems: the same as in 0.1.4, and `position: sticky` headers scroll away.

## v0.1.4

- Ctrl+F finds words on a page, counts them and marks them.
- The address bar offers bookmarks and pages you know while you type. What you type stays on your
  computer until you press Enter.
- "Save page as" works, with Ctrl+S too.
- Pages and videos can go fullscreen, and F11 hides the bars like Chrome does. Esc leaves.
- Pages hear when the window gets another size.
- GitHub shows the commit messages and dates in its file lists. Scripts got the wrong `this` in
  arrow functions inside other arrow functions, which many sites use.
- YouTube's player is complete: it fills the screen in fullscreen and has its autoplay switch.
  Links to style sheets that were loaded before never got their `load` event.

Known problems:

- YouTube videos stop after about 35 to 50 seconds with "Something went wrong". This was so in
  0.1.3 already, whose notes didn't say it. YouTube checks for automated browsers, doesn't accept
  Crust, and stops sending the video.
- Heavy pages such as YouTube take 10 to 20 seconds until everything is there, and use about
  1.2 GB. Going fullscreen there takes 7 to 12 seconds until the video fills the screen.
- Protected video (DRM) doesn't play yet.
- There is no sandbox around pages yet, so think twice before signing in anywhere.
- Downloads can't be paused. Printing, uploading files and extensions are missing.

## v0.1.3

- You stay signed in after closing Crust: cookies and what sites save with `localStorage` are kept,
  encrypted with your Windows account. Incognito windows keep nothing. "Delete browsing data" now
  deletes both.
- Crust can be made the default browser in Windows' settings, once it is installed under
  `%LOCALAPPDATA%\Programs`. It opens files and several addresses from the command line, too.
- Downloads work. A button shows how far they are, they can be canceled, and Windows checks
  programs from the internet before it opens them. Settings can ask where each file goes.
- Right-click menus on pages, links, pictures, selected text and text fields.
- Zooming doesn't load the page again. Ctrl+wheel works too.
- Middle-click and Ctrl+click open links in a background tab.
- More of Chrome's shortcuts: Ctrl+1 to Ctrl+9, Ctrl+Page Up and Page Down, Ctrl+K, Alt+D, F6,
  Alt+Home, Ctrl+Shift+R, and the side buttons of a mouse.
- The window opens where it was, in the size it had.
- Mail and phone links open the program for them.

Known problems:

- Heavy pages such as YouTube take 10 to 20 seconds until everything is there.
- Protected video (DRM) doesn't play yet.
- There is no sandbox around pages yet, so think twice before signing in anywhere.
- Downloads can't be paused. Printing, uploading files, finding text on a page and extensions
  are missing.

## v0.1.2

- The window no longer freezes while pages load. Each page runs on a thread of its
  own, and the longest pause on GitHub went from 5.8 seconds to 33 ms.
- YouTube videos play, with everything around them.
- A page that crashes only loses its own tab.
- Tabs in the background stop drawing and use much less of the processor.
- The bookmarks bar shows icons, and looks like Chrome's.
- A click in the address bar selects the whole address, and new tabs start empty.
- GitHub's home page works, animations included.
- Big scripts load faster. Scripts can use `element.animate()`, and more of what
  Chrome offers them.
- Dates, numbers and money are written like in Chrome, in your own time zone.
- Saved passwords are encrypted with your Windows account.
- Menu items and settings that do nothing yet are gray and say so.

Known problems:

- Heavy pages such as YouTube take 10 to 20 seconds until everything is there.
- Protected video (DRM) doesn't play yet.
- There is no sandbox around pages yet, so think twice before signing in anywhere.
- Right-click menus on pages, downloads, printing and extensions are missing.

## v0.1.1

- Pages show up again. In v0.1.0 a page could load and still stay blank.
- YouTube's home page opens. Its largest script took over 17 seconds to read before
  the page could start, and now takes about 4. Other script-heavy sites gain too.
- The window has the shapes and sizes of Chrome's, in Crust's colors.
- One icon everywhere: the lifelike slice of toast.

Known problems:

- YouTube's search page can hang the window for a minute.
- YouTube videos don't play yet.
