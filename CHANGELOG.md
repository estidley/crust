# Changes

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
