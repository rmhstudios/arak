# Changes to Wine

Applied in order to the CrossOver 26.3 sources. Each file says at the top what
it fixes and how that was found.

All but those from 1001 on come from the [Highball engine](https://github.com/gauthierpiarrette/highball-engine)'s
series and keep its numbers, which is why the switches some of them read start
with `HB_`. Like Wine they are LGPL-2.1-or-later. Authors are in the last column
and in the files.

| Patch | What it does | Seen in | From |
|---|---|---|---|
| 0001 | The Windows user was named "crossover", so a bottle moved to this engine got a second profile. | any bottle moved here | Highball |
| 0002 | Launchers failed their Direct3D 11 check because wined3d picked Vulkan first. | Warframe and Rockstar launchers | Highball |
| 0003 | Lets a DLL folder go in front of Wine's own, for renderer overlays. | Highball's renderer overlays | MacPorts GPTK patch 1005 |
| 0005 | A job hand-off that signals twice lost the second wake-up and froze map loads. | Counter-Strike: Global Offensive (legacy) | Highball |
| 0006 | Extra command-line switches per program, for launcher browsers that never forward them. | Rockstar and other launchers' browsers | Highball |
| 0007 | Launcher browser windows stayed black, sign-in pages included. | Steam, Rockstar Games Launcher, Ubisoft Connect | Highball, after the bug's reference patch |
| 0008 | Fiber-based games read the wrong fiber pointer and crashed on a fiber switch. | Marvel's Guardians of the Galaxy (not confirmed) | Highball |
| 0009 | 0008 overwrote a macOS scheduling value, so a game hung on a black window. | Metaphor: ReFantazio | Highball |
| 0010 | Unity and Unreal game videos stayed blank under DXMT. | The Last Flame, Blue Archive | Proton |
| 0011 | Unity games read garbage error codes ("Unknown error" on a missing save). | The Last Flame | Highball |
| 0012 | 32-bit programs no longer relaunch through a detached start.exe, and x87 maths can run faster. | 32-bit programs (Half-Life 2 measured) | athei |
| 0013 | One old module without the NX flag made a whole process crawl under Rosetta. | old 32-bit games (highball#165) | athei |
| 0014 | The wineserver grew until memory ran out, flooding the log with msync warnings. | My Summer Car | Highball |
| 0015 | Short audio dropouts at 48 kHz. | Counter-Strike 2 | Highball |
| 0016 | A stray error code left by 0011 stopped an installer. | Rockstar Games Launcher installer | Highball |
| 0017 | A missing Windows function killed the game once its window opened. | Forza Horizon 6 | Paul Gofman |
| 0018 | Programs saw their memory use as tens of gigabytes and warned of low memory. | Forza Horizon 6 | Highball |
| 0019 | Saved credentials went missing, so Xbox games asked for a sign-in at every launch. | Forza Horizon 6 | Highball |
| 0020 | In Retina mode some screen-size queries came back doubled, cropping fullscreen games. | Red Dead Redemption 2, Team Fortress 2 | athei |
| 0021 | Games written for OpenGL ES 2 crashed at start. | Paperback: The Game | Highball |
| 0022 | Side and back channels were swapped, and back centre missing, in 7.1 and 7.1.4 spatial audio. | Forza Horizon 6 | Tx |
| 0023 | Surround sound on a two-channel Mac kept only front left and right (no voices, no engine). | Forza Horizon 6 | Tx |
| 0024 | Programs looking up installed app packages got none and waited forever. | Forza Horizon 4, Steelrising | Paul Gofman (Proton) |
| 0025 | Closing asynchronous I/O could crash a program. | Scam With Your Friends | Moritz Jost |
| 0026 | A Mac set to Istanbul reported Riyadh's time zone, and Rockstar's sign in refused it (#1.000.7). | Rockstar Games Launcher in Turkey | Highball |
| 0027 | A program's DLLs kept in its `<exe>.local` folder were never found, so it stopped before its first window. | Fahrenheit: Indigo Prophecy Remastered | Highball |
| 0028 | A fault inside Apple's Metal or D3DMetal threads froze the game forever instead of crashing it. | GravityMark (Direct3D 12 on D3DMetal) | cyber-prinzesse |
| 0030 | Steam's client service ended the moment it set its GPU scheduling class, and a game's Steam overlay could freeze it. | Steam (SteamService.dll), Satisfactory's overlay (#699) | Highball |
| 0031 | A game whose fiber threads call Apple's graphics code directly exited before its window. | Diablo II: Resurrected (#371) | Highball |
| 0034 | Online sessions never started: macOS refuses IPv4 options on a dual-stack UDP socket, so the game closed its socket. | Forza Horizon 6 (online) | prsloan |
| 0035 | `SIO_UDP_NETRESET` failed with 10045, set by the same game socket right before matchmaking. | Forza Horizon 6 (online) | Mikhail Zhadanov |
| 1001 | Waking a thread that waits for several objects took a detour through the wineserver. | Everything | Arak |
| 1002 | Steam sometimes hung at "Update complete, launching Steam..." because network I/O ended after its memory was freed. | Steam | Arak |
| 1003 | A key press or a mouse movement took several refreshes to show. | Everything | Arak |
| 1004 | Lets Windows games use the Mac's own Steam, when Arak asks for it. | Every Steam game | Valve (Proton), ported by Daniel Risto |
