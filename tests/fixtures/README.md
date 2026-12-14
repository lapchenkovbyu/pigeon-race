# Failure scenario (`scenario.json`)

Race `R-2026-06-01`, release 07:00:00Z. Lofts: L1 60 000 m, L2 75 000 m, L3 90 000 m.
Events are posted in file order: shuffled, with retries, the race event arriving after some
arrivals, and the clock fix and ring replacements arriving last.

| Ring | Loft | What happens | First arrival (true) | Flight | Speed m/min |
| --- | --- | --- | --- | --- | --- |
| UA-26-0005 | L3 | Read as `UA-26-1005`; chain `0005 -> 0105 -> 1005` sent last, links in reverse order | 07:57:00 | 57 min | 90000/57 = **1578.95** |
| UA-26-0006 | L3 | Repeat entry after a power cut, on a clock never checked (cannot be earlier than seq 2) | 08:00:00 | 60 min | **1500.00** |
| UA-26-0003 | L2 | T-L2 lost power before the race (power_on seq 11, posted after its arrivals); clock_check seq 14 says clock 04:00 = 09:00 true, offset +2026-06-01T05:00 | clock 02:55 -> 07:55:00 | 55 min | 75000/55 = **1363.64** |
| UA-26-0001 | L1 | Arrival before release (06:40), first real one, a repeat; seq 2 sent three times | 07:48:00 | 48 min | **1250.00** |
| UA-26-0002 | L1 | Plain | 07:52:30 | 52.5 min | 60000/52.5 = **1142.86** |
| UA-26-0004 | L2 | Same power cut as 0003 | clock 03:07:30 -> 08:07:30 | 67.5 min | 75000/67.5 = **1111.11** |
| UA-26-0007 | L1 | Never arrives | - | - | not listed |

Also ignored: `UA-26-0999` (not entered) and a T-L2 arrival of `UA-26-0003` for another race (`R-2026-05-25`).
