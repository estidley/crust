# Ten everyday browsing tasks

Windows, 29 December 2026. Crust preview faf4946 (0.1.12) and Chrome 159.0.8154.113. One matched observation per task, fresh signed-out profiles, one browser at a time.

Start timing at process launch. Use a 1280 by 900 window and open the linked page directly. Check for the named content every half second for 12 seconds. Record the first sample that shows it. A window, placeholder or browser check does not count. Alternate which browser goes first across non-video tasks. The matched YouTube replay ran Crust first. Leave site challenges alone.

For the short YouTube video, use the centered Play button at 12 seconds. Check every quarter second for the next three seconds, then every second through 34 seconds. Record private memory in MiB across the browser process tree at the end of each task (psutil USS). Chrome ran with the comparison tool’s startup options and muted audio. Keep Crust’s default shields. Live content, advertising and network timing can differ.

|Site and task|Crust|Chrome|Crust MiB|Chrome MiB|Observation|
|---|---:|---:|---:|---:|---|
|[YouTube](https://www.youtube.com/watch?v=jNQXAC9IVRw&autoplay=1&mute=1) · Show the title and player on Me at the zoo|11 s|4 s|1154|584|Both showed moving video by the 0.5 s sample after Play and the end screen by 32 s from launch.|
|[Wikipedia](https://en.wikipedia.org/wiki/Golden_Gate_Bridge) · Read the Golden Gate Bridge introduction|1 s|1.5 s|384|286|The article appeared briefly before a donation panel moved it down in both browsers.|
|[Google Search](https://www.google.com/search?q=how+to+make+pancakes) · Find how to make pancakes|Challenge|2 s|224|423|Chrome showed an answer. Google showed an unusual-traffic check in Crust.|
|[BBC News](https://www.bbc.com/news) · See the lead headline and photos|1 s|1.5 s|280|866|Crust showed fewer surrounding controls and no top ad.|
|[National Weather Service](https://forecast.weather.gov/MapClick.php?lat=47.6062&lon=-122.3321) · See the Seattle forecast header and station|1.5 s|2 s|307|298|Both showed the forecast page. The temperature sat lower in Crust.|
|[OpenStreetMap](https://www.openstreetmap.org/#map=15/37.8080/-122.4177) · See streets near the San Francisco waterfront|No tiles|2 s|279|240|Crust showed map controls and fallback text but no visible street tiles by 12 s.|
|[eBay](https://www.ebay.com/sch/i.html?_nkw=wireless+mouse) · Find listings for a wireless mouse|Error|3 s|115|751|Crust got an error page. Chrome passed a browser check and displayed listings.|
|[GitHub](https://github.com/rust-lang/rust) · Read the Rust repository file list|2 s|1.5 s|378|289|File names appeared before commit details. Crust rearranged its toolbar after the list appeared.|
|[Reddit](https://www.reddit.com/r/aww/) · Open the r/aww feed|Logo only|Challenge|116|259|Neither reached posts. Chrome got a human check and Crust stayed on the Reddit logo.|
|[Allrecipes](https://www.allrecipes.com/recipe/21014/good-old-fashioned-pancakes/) · Read the pancake recipe title and summary|5 s|1.5 s|350|1139|Crust displayed an enable-JavaScript-and-cookies message before the recipe appeared.|

## Playback and follow-up

The title and channel appeared at 11 s in Crust and 4 s in Chrome. Both showed moving video by the second quarter-second sample after Play and reached the end screen by 32 s from launch. Crust used 1,154 MiB versus 584 MiB at 34 s. The short clip cannot establish frame-rate or long-session parity.

[Longer video](https://www.youtube.com/watch?v=rfscVS0vtbw). On the longer Python tutorial, Crust showed lesson frames from the 34 s sample through 56 s. At 58 s from launch the player showed “Something went wrong” and stayed there through 82 s. Chrome showed preroll ads and then the lesson, which was playing at the end. The Crust player moved during loading, so Play was clicked separately around 31 s, compared with 12 s in Chrome. This documents a failure in Crust. It does not compare equal durations of lesson playback or identify the cause.

## What to investigate first

1. Reproduce the playback stop. Distinguish service responses from player and decoder failures. Respect all service restrictions. Measure title rendering and memory separately.
2. Inspect OpenStreetMap tile requests and painting. Page controls alone were a false indication of readiness.
3. Check why the Allrecipes page waited on a script and cookie prompt. Investigate BBC and GitHub layout differences separately from first paint.
4. Record website challenges separately from timings. A failed page can consume less memory simply because its content never loaded.

## Follow-up on 11317b5

Two fresh signed-out Crust runs using the same window and 12 second observation period. Keep the original comparison above intact.

- OpenStreetMap still failed. The fallback text disappeared and narrow strips of imagery were visible. A separate debug trace showed loaded tiles positioned across the viewport. The center remained white. Investigate painting and clipping before changing network behavior again.
- Allrecipes showed the title and summary at the 1 second sample and used 336 MiB at the end. The earlier prompt did not appear. Live responses vary, so this single observation cannot establish a speedup from the patch.
