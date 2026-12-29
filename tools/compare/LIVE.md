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

## Longer playback trace

Set CRUST_MEDIA_TRACE=1 and redirect standard error to a local file. Filter for lines beginning with
`media `. Times are milliseconds from the first traced media activity in this process. Player IDs
distinguish elements and turn numbers distinguish loads. The frame total includes estimated skipped
intervals. It counts the native frame pipeline, not final screen presentation. The trace excludes
addresses and media bytes. Other standard error output may contain site details.

A single release run on the preview with tracing added opened the Python lesson above in a fresh
profile. Play was clicked at 12.028 s from launch. The last screenshot at 140 s still showed the
player error. Private memory sampled every 10 s from 20 through 140 s ranged from 1340 to 1370 MiB.

|Seconds from native playing event|Observation|
|---:|---|
|0|Player 2, turn 4, frame total 1|
|8.416, 16.290, 20.239|Stalled events while the frame count continued advancing|
|16.860|Last source buffer updateend, 21.321 s before pause|
|38.181|Pause at frame total 1147, zero estimated drops|

No native engine or buffer error event was logged. There were no more media events through the end
of observation. The sustained rate before the pause was about 30 frames per second. This trace cannot
tell why buffer updates stopped, whether a request failed, or what initiated the pause. Check the
request lifecycle before changing the decoder. Keep site checks intact.

## Direct binary fetch delivery

The binary-fetch branch hands each streamed fetch piece to Boa as an aligned byte block. This
removes the intermediate Latin-1 string and its conversion back to bytes. It still copies from
the network collection buffer. Whole responses keep their original path. With CRUST_MEDIA_TRACE
set, lines starting with `fetch ` include the page and request numbers, status, size and completion
or failure on the media clock. They omit URLs, headers and contents.

A fresh release run of the Python lesson clicked Play 12.031 s after launch. In the first minute
16 streamed chunks delivered 1,975,193 bytes across three responses. All three reached end.
Player 2, turn 4 played for 39.133 s and added 1,173 frames with zero estimated drops. The last
buffer update ended 21.959 s before pause. Ten 126-byte HTTP 200 responses arrived between
30.860 and 49.994 s on the trace clock. Pause came at 50.075 s. Earlier requests included HTTP
400, HTTP 403 and two blocked fetches. The trace cannot attribute any of these to the video.
The error was visible at the 60 s screenshot. There was no native error event for that load.

Private memory at 20, 30, 40 and 50 s from launch was 1346, 1356, 1352 and 1356 MiB compared
with 1358, 1353, 1370 and 1363 MiB previously. These observations do not establish a speed or
memory win. The window size and title changed during the observation period and another load
started. Exclude the later samples from comparisons. The run cannot verify uninterrupted playback.

## Busy page cleanup

Compared with 87a91a9, the busy-script-cleanup branch also frees compiled scripts' discarded
syntax trees when a page or worker never reaches idle. Trees wait ten seconds. Each pass checks
a one millisecond budget between trees. Dropping one tree can take longer. Idle cleanup still
empties the queue. Set CRUST_SCRIPT_CLEANUP=1 to log how many old trees each busy pass frees.

One signed-out release run per build, same Python lesson, 1280 by 900, Play at 12.031 seconds.
Private memory covers the process tree. Samples are seconds after launch, before the first pause.

|Seconds|87a91a9 MiB|Cleanup MiB|Cumulative trees freed by busy passes|
|---:|---:|---:|---:|
|20|1346|976|40|
|30|1356|1069|43|
|40|1352|1107|45|
|50|1356|1094|45|

The four sample means were 1352.5 and 1061.5 MiB (21.5% lower). Live content and allocator
behavior can differ, and the samples are from one run per build. This does not measure the size
of the syntax trees directly. The new run played for 39.049 s, adding 1172 native frames with
zero estimated drops. The player error persisted through the final screenshot at 140 s.
No speed or playback reliability improvement is established.

## Background video and Memory Saver

The background-video branch starts trimming when a tab becomes hidden with Memory Saver on.
This is separate from the 20 second grace period for images. Returning to the tab or turning
off Memory Saver restores the normal buffering policy. Closing the tab shuts down its players.

- For files served with HTTP 206 and Content-Range, Crust keeps the current 256 KiB block and
  up to eight ahead. Whole files and sources without proven range support keep their normal
  behavior. The limit applies to Crust's range cache, excluding decoder memory and other data.
- For open, finite MediaSource video, the browser requests removal of played material at roughly
  ten second intervals, leaving a ten second margin for decoding. A paused player can also drop
  material beyond fifteen seconds ahead once per hidden visit. A site may append again. A playing
  video retains the forward buffer for uninterrupted sound. Explicit live ranges, infinite
  durations, ended sources and audio-only elements are excluded. Sites must provide discarded
  data again for a long seek or continued playback beyond a trimmed range.

The local Windows test loaded a muted 70 second fragmented H.264 video, sought to 30 s and hid
the tab. The range narrowed to 20-45 s. On return, the page appended the remaining video,
reported a buffered end beyond 65 s and played past 31 s. The site saw only its own two updates.
This checks playback and buffer ranges, not process RAM, network savings or YouTube compatibility.
Three other checks covered range retention, whole-file reads and Memory Saver transitions.

To reproduce the ignored integration test, set CRUST_TEST_FMP4 to the absolute path of a local
70 second H.264 fragmented MP4 with one keyframe per second. The test used a silent blue frame
at 160 by 90, five frames per second, baseline profile, empty_moov and frag_keyframe.
From native run `cargo test --locked --offline -j 1 --bin crust-native -- background_video_trims_and_resumes --ignored --test-threads=1`.

## Hidden frame transfers

With Memory Saver on, Crust continues to ask Windows for video ticks while hidden. It skips
copying pixels from the GPU, converting them and requesting repaints. A canvas request wakes
frame transfers for one second after the last request. Returning to the video refreshes the frame
and resets the cadence estimate so the hidden interval does not count as dropped frames.

Two Windows integration checks passed with the local fragmented MP4 described above. Run the
same command with the filter `background_video_` to include both. One starts playback in a
hidden tab and verifies new frames on return. The other checks trimming, refill, switching away
during playback, advancing media time, visible frames after return and a hidden canvas read.
An earlier experiment that stopped video ticks entirely left a newly hidden player at zero
seconds. That version was discarded.

Single release comparison, fresh profiles, Memory Saver and media tracing enabled. Open a
local muted 25 s fragmented H.264 video at 1280 by 720 and 30 fps in the first tab with a
blank second tab selected. The video is a solid color. Measure process tree user and system
CPU time from 5 to 15 seconds after launch and private memory at 15 seconds. The shared sample
at about 11.86 seconds of playback showed 356 frame transfers before and zero afterward.

|Build|CPU seconds in 10 s|Private MiB|Playback clock at shared sample|
|---|---:|---:|---:|
|cec5a7a|0.921875|224|11.865 s|
|Hidden frame change|0.171875|155|11.864 s|

These are single observations. The frame count measures Crust transfers, not hardware decoder
work. The clip has no audio track. This does not establish YouTube reliability, sound quality,
or savings across many tabs.

## Live YouTube tab switch on 34aa4ca

One fresh signed-out profile with the Python lesson in the second tab. Play was pressed at
12.034 s from launch. Switch away 11 s after Play and back at 23 s. Observe through 125 s
after Play. Two preroll ads ran, so the switch tested the ads. The other tab unexpectedly
showed a DuckDuckGo challenge because Crust searched for about:blank. Leave the challenge
alone. This run cannot be used as a blank-tab comparison or a measure of CPU savings.

The native frame count was 187 from 12 through 23 s after Play while the other tab was selected.
The first ad ended and the second started while hidden. The YouTube tab was selected at the
0.25 s return sample and the count reached 189 at 0.5 s. This bounds the observed transfer
restart, not the latency to present a frame on screen. Private memory for the entire browser
ranged from 1057 to 1074 MiB in those hidden samples.

The lesson played from 36.349 to 83.182 s on the media clock, adding 1405 frames with no
estimated drops. The error remained visible at the final observation. The cause is unresolved.
The subsequent address fix was verified separately by launching about:blank#local in a fresh
release profile and checking the address, window title and empty content area.

## Returning to a paused stream

With Memory Saver on, open a local muted 640 by 360 fragmented MP4 in an open MediaSource
and a second blank tab. Append 60 seconds, seek to 30 seconds, play briefly and pause.
Switch to the blank tab for five seconds. Switch back, stay paused for three seconds
and then resume. Record the source buffer range, media clock and paused state once
a second. Compare the player picture before hiding and after returning.

In one Windows release run the clock held at 31.994 seconds. The range went from 0–60
to 22–47 seconds. The same frame (767 at 31.958 seconds) appeared before and after
the switch. Playback then advanced past 35 seconds. The tab was still paused when
the restored frame was checked. The previous build already trimmed the buffered range.
The new change lets the player drop both references to its displayed pixels while hidden.
A renderer or a page using a canvas can still hold pixels independently.

This checks one local stream without a refill. It does not establish a memory saving
per tab, sustained playback beyond the retained range, or YouTube performance.

## Single startup scan experiment

Open the same short YouTube page as above, one fresh profile at a time in the order
shown. Sample every half second from launch through 16 seconds, without clicking Play.
Count the first video picture separately from the first sample that shows both the
on-page title and the player. Private memory covers the browser process tree at 16 s.

|Build|First picture|Title and player|Private MiB|
|---|---:|---:|---:|
|Preview 4a57303|1.5 s|11 s|862|
|Chrome|1.5 s|5 s|647|
|Single scan experiment|2.5 s|12.5 s|1071|

Three focused tests passed for script order, reading inline scripts ahead and
preserving completed responses when a duplicate tag arrives. The experiment
avoids two walks of the document during startup. The duplicate tag fix prevents
a completed or failed response from being overwritten with a pending state.

The experiment took 10 seconds from picture to title, compared with 9.5 on the preview
and 3.5 in Chrome. One run per build cannot assign the difference to the code change.
Keep the experiment separate. Measure time spent executing scripts and updating layout
between these milestones before doing more work on discovery.
