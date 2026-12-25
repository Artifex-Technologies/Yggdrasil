# Wallpapers that go through the day (yggdrasil-daylight)

One drawing that is lit twelve times, and the sky of a real place over it. A day file (`NAME.day`) holds for each point the number
of a color that has a value in each of twelve lights, the group of lamps that shines there, and how much open sky there is. For a
time and a place this library mixes the two nearest lights, lays the lamps over them that burn at that hour, and puts the sun and
the moon behind the hills, the moon in its real phase and with its dark patches.

It is a library: it opens no window, starts no thread and asks no network. Whoever calls it says what time it is, or takes
`Moment::now()`, the computer's own time and place.

Who uses it: the panel (`packages/panel/src/daywall.rs`, the desktop's wallpaper), the lock screen (`packages/lock/src/daywall.rs`) and
Settings (`packages/settings/src/wallday.rs`, the small pictures of each light and the times of sunrise and sunset).

```rust
let day = Day::open(path)?;
let (place, _) = place::find(&place::Files::system(), hours); // hours: how far the clock is ahead of UTC
let view = View::new(4, 0, 0, 3440, 1440);                    // each point 4 x 4: the whole of 860 x 360 points
let mut shown = None;                                         // what this screen's buffer holds
let new = day.frame(now, place, hours, &view, &mut buffer, &mut shown)?;
let again = day.next(now, place, hours);
```

`frame` writes rows of blue, green, red and alpha, as a Wayland shared memory buffer (`argb8888`, `xrgb8888`) has them. When
every point would be the same as in `shown` it says `false` and does not touch the buffer. A `View` can cut any part out of the
enlarged picture, and its `stride` puts that into a part of a larger buffer. For a picture that stays at one hour,
`day.paint(&day.still(Phase::Sunset), &view, &mut buffer)` draws it once.

For a wallpaper there is a shorter way (the lock screen paints the whole picture instead of `cover`, for its other sizes and blurred copy):

```rust
let day = Day::beside(picture, "himeji.day")?;          // only an ordinary file beside a PNG of the same size
let made = Moment::now();                               // time, place and the clock's distance to UTC
let (look, again) = day.lit(light, &made);              // the light a person chose; again: None when it stays in one
day.cover(&look, &facts.place(day.size(), (w, h)), &mut buffer, w, h, || stop);
// later: made.is_past(again, &Moment::now()), also when the clock was set back, and in another place or time zone
```

A debug build reads the time from the file that `YGGDRASIL_TEST_TIME` names (seconds since 1970), for tests. An optimized build does not
have that code.

## The day file

gzip (one member, nothing after it) around these pieces, one directly after the other. Numbers of more than one byte have their
lowest byte first; tables of points go row by row from the top, each row from the left.

| Bytes | What |
| --- | --- |
| 4 | `DAY1` |
| 4 | the length of the head in bytes, up to 1 MB |
| that many | the head, JSON in UTF-8 |
| `colours` x 12 x 3 | each color in the twelve lights, red, green and blue (sRGB): color 0 in light 0, color 0 in light 1, ... |
| `lamps` x 4 | the lamps' colors: red, green, blue, and how much of a point the light covers (255: all of it). Number 0 is for the points without a lamp and is never seen |
| `w` x `h` | the number of each point's color, its low byte |
| `w` x `h` | the same, its high byte |
| `w` x `h` | the group of lamps that shines on each point: 0 none, 1 the first of `groups` |
| `w` x `h` | the number of the lamp color there |
| `w` x `h` | how much open sky the point has: 0 land, 255 sky, between them a cloud or mist that the sun shines through |

Unpacked it has at most 32 MB, and a picture at most 4096 x 4096 points, 65536 colors, 256 lamp colors and 255 groups.

The twelve lights, in their order, and the sun's height in degrees that each is drawn for:

| | Light | Sun | | Light | Sun |
| --- | --- | --- | --- | --- | --- |
| 0 | night | -16 and lower | 6 | noon | its highest |
| 1 | first light | -9, morning | 7 | afternoon | halfway down, about 16 |
| 2 | dawn | -4, morning | 8 | golden hour | 5, evening |
| 3 | sunrise | -0.5, morning | 9 | sunset | -0.5, evening |
| 4 | early morning | 5, morning | 10 | dusk | -4, evening |
| 5 | morning | halfway up, about 16 | 11 | blue hour | -9, evening |

From 5 degrees on the hour counts and no longer the height, so a low winter's sun has a noon too. The colors are those with all
lamps off and without sun and moon. Stars, birds and whatever else comes and goes with the light are part of the colors.

The head:

| Key | What | Without it |
| --- | --- | --- |
| `w`, `h` | the picture's width and height in points | the file is refused |
| `colours`, `lamps` | how many colors and lamp colors the tables have (at least 1 each) | refused |
| `rise`, `set` | `[x, y]`: the points of the skyline where the sun's upper edge comes up and goes down | refused |
| `degree` | how many points high a degree is | refused |
| `groups` | the groups of lamps, `[]` for none; see below | refused |
| `disc`, `moon` | the radius of the sun and of the moon in points | 12 and 11 |
| `lowsun` | the low sun's color, `"#rrggbb"`; high up it is `#fffbe6` | `#ffb45e` |
| `lowset` | the same in the evening | `lowsun` |
| `mooncolour` | the moon's color | `#eef3df` |
| `moonhalo` | the glow around the moon: the night sky's own color, lighter, looks best | `mooncolour` |

A group of lamps:

| Key | What | Without it |
| --- | --- | --- |
| `on` | the height of the evening's sun, in degrees, at which it goes on | the file is refused |
| `off` | the hour of the clock at which it goes off, counted on after midnight (24.5 is half past twelve at night) | it burns until the morning |
| `early` | the hour of the morning at which it goes on again | it does not |
| `out` | the height of the morning's sun at which it goes off | 0 |

`w`, `h`, `colours` and `lamps` are whole numbers, written without a point. The numbers of `rise` and `set` lie between -100000 and
100000, `degree` between 0 and 4096, `disc` and `moon` between 0.5 and 4096; a file with others is refused. A picture without a sun or
a moon has no open sky.

Every other key is passed over, so a file can carry its title, its sources or a name for each group.

`Draft` in `tests/daylight/files.rs` writes a whole file in some forty lines. What a file gets wrong is said in a few words
("it ends too early", "a point has a color that is not there"). A file can come from anywhere, so nothing in it is believed: every
length is checked before anything is taken, nothing behind the last table is unpacked, and a pipe or a device is not opened.

## The sky

Sun and moon come from the short formulas of the almanacs. Held against real ones for ten places from Tromso over Quito and both
sides of the date line to McMurdo:

| What | How far from the almanac |
| --- | --- |
| sunrise and sunset at both solstices and both equinoxes of 2026, and at Tromso a few days before and after the midnight sun and the polar night | 34 seconds at most, and the almanac gives whole minutes |
| the sun's height and direction, 13,340 times in 2026 and 2027 | 0.011 degrees at most |
| the moon's height and direction, as many times | 0.48 degrees at most |
| new, half and full moon in 1965, 2026, 2027 and 2050 | half an hour at most |

The sources are the U.S. Naval Observatory and NASA/JPL's Horizons; the tests carry a part of their numbers. A place in the far
north has no sunrise in summer, and its low evening light goes over into the morning's. The picture's sun goes from `rise` to `set`
in the south of the world too, where a person sees it go the other way; the moon stands on its head there, as it should.

## The four phases

| Phase | The sun | The clock, for the lamps |
| --- | --- | --- |
| Sunrise | 2.7 degrees high in the east, 1100 seconds after it has come up | 06:14 |
| Day | noon | 12:00 |
| Sunset | 1.4 degrees high in the west, 700 seconds before it goes down | 17:53 |
| Night | far under the horizon | 22:50 |

These are the hours of the four buttons on the [website's page](https://artifextech.sh/upcoming/), on a day in March or September,
40 degrees north. No place is needed. The sun stands still, and there is no moon, because a phase of the moon belongs to a day.

## When the picture next looks different

`next` looks ahead minute by minute, for an hour at most. The picture looks different when a group of lamps goes on or off, when one
of its colors has moved by two steps of 255 or more, or when the sun or the moon has come, gone or moved by one of the picture's
points. That is each minute while the sun comes up, every one to three minutes around noon, and up to an hour at night without a
moon in the picture: 620 to 1040 pictures a day for the three I have measured. The clock's distance to UTC is taken as it is at
the time of asking, so a change to summer time reaches the lamps at the next look.

## The place

1. The place chosen by hand for the weather (`~/.config/yggdrasil/weather.json`). One that the weather found by itself from the
   network address does not count.
2. The main city of the time zone: the zone from `TZ` or from the link `/etc/localtime`, its place from `zone1970.tab` or `zone.tab`
   in `/usr/share/zoneinfo`; an old name such as `US/Pacific` leads to its new one through `tzdata.zi` or `backward`.
   The weather looks in the same tables (`timezone` in `packages/yggdrasil-conf`).
3. The clock: 15 degrees of longitude for each hour ahead of UTC (west: behind it) (in summer time an hour too far east), 40 degrees north.

## Measured

The processor's time in one thread for a picture of 3440 x 1440 points out of one of 860 x 360, optimized build, on my PC, over 96
moments of a day with a nearly full moon:

| | Middle | Most |
| --- | --- | --- |
| a picture into new memory, mixing and all | 3.0 to 5.9 ms | 9.1 ms |
| finding out that nothing has changed | 0.2 to 0.4 ms | 0.8 ms |
| when to look again | 0.1 to 0.4 ms | 0.9 ms |
| reading the file, once | 5 to 11 ms | |

The PC was busy with other work meanwhile, which is why the numbers lie apart. A Raspberry Pi has not been measured.

`cargo run --release --example frames -- FILE.day time` measures it again. With `FILE.day FOLDER LATITUDE LONGITUDE HOURS SCALE TIME...`
behind the two dashes it writes pictures to look at.

## Tests

`cargo test` holds the sky against the almanacs, 24 moments of a small picture against the program that packs my pictures (every
point within one step of 255), thousands of spoiled files against the reader, and the place against made-up folders. One step can
differ because a mixed color is rounded to a byte before a glow or a lamp lies over it; that is also why two pictures that are
called the same are the same in every point. Three finished pictures were held against that program at the same 24 moments: no point
is further away than that step, and about one value in a hundred is that far.
