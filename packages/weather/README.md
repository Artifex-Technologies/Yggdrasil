# yggdrasil-weather

Weather for the Yggdrasil top bar: the temperature from several independent models with an honest
uncertainty range, rain for the next two hours in 15-minute steps, and rain by the hour for the next twelve.

## Your place

No terminal needed: Settings > General > Weather, or click the weather in the top bar, then Settings on its card. The card (drawn by the panel, like every
top bar add-on; no window) offers three ways to know where you are:

| Choice | How | What leaves this computer |
|---|---|---|
| From time zone (the default) | the main city of the system's time zone, worked out each time from the zone tables in `/usr/share/zoneinfo` (or in the folder `TZDIR` names, when they are there); an old zone name such as `US/Pacific` leads to its new one. `UTC`, `Etc/GMT+5`, `EST` and the like name no place: the card asks for one, and a press on this choice says why | nothing (rough: a time zone can span hundreds of kilometres) |
| Automatic | your IP address, looked up at [beaconDB](https://beacondb.net/), an open, non-profit location service (city level at best, often only the region); checked again every few hours by `watch`, so a laptop follows you. No Wi-Fi networks and no hardware IDs are read or sent. While a VPN is on (a NetworkManager VPN or WireGuard connection, or internet traffic going through a tun or WireGuard interface) nothing is asked, as the address would be the VPN server's: the card says "Location is off while a VPN is on" and the last place found stays | your IP address only, to beaconDB, only when it checks (the request is `{"considerIp":true}` and nothing else); the result is rounded to two decimals (about 1 km) |
| Chosen location | type a city in the card's search box and press Enter (Open-Meteo's place search), then pick it; the last pick is remembered, so you can switch back to it | the name you type, when you press Enter (nothing while typing) |

Units (Celsius or Fahrenheit) are on the same card. What the card is showing (settings, the search) lives in the runtime
folder and is forgotten after ten minutes. From a terminal, the same choices are
`yggdrasil-weather locate` (automatic, now), `set-location "Your city"` or `set-location --coords LAT LON [NAME]`,
and `units metric|us`.

## Commands

| Command | What it does |
|---|---|
| `panel` | One JSON object for the Yggdrasil panel's bar add-on slot (`weather.conf`, kind `bar-item`): the temperature and, when rain is coming, "rain in 25 min"; while it rains, the rate in mm/h (in/h with Fahrenheit). The card lists the models' range, the nearest measured temperature, when rain starts or stops, and one row for the rain of the next 12 hours: from the driest to the wettest hour, with the sum under it. A click on it opens a row for every hour. |
| `press ID [TEXT]` | A press on the card, run by the panel (`act` in `weather.conf`): `view:settings`, `view:normal`, `mode:auto` (asks beaconDB, only then), `mode:timezone`, `mode:manual`, `search TEXT` (only stores it), `search-go`, `pick:N`, `units:metric`, `units:us`. The panel then runs `panel` again, which reads the forecast from a 10-minute cache (`~/.cache/yggdrasil/weather/`), so the card answers at once. |
| `place [...]` | The same choices for another program (Settings > Weather asks it), answered as one JSON object: `place` (what is so now), `place auto`, `timezone` or `chosen`, `place units metric` or `us`, `place kp off`, `always` or `from [1-9]` (the Kp index in the pill), `place warnings off`, `card` or `notify` (`warned_by` in the answer names the service, or is null where none is asked), `place search CITY` (the answer has the `results`), `place at LAT LON NAME` (one of them). `said` is what the card would say, `failed` whether it could not be done; the place is then the one from before. |
| `watch` | Run every 10 minutes by `yggdrasil-weather-nowcast.timer`: one desktop notification when rain is expected to start within 30 minutes ("Rain in about 20 min", with its intensity and when it should be dry again). A shower is announced once, even when its expected start moves by a step or two. |
| `warnings` | Started with `watch` by the same timer, in a service of its own that also runs during a game: one notification for each new severe or extreme warning of the official service (see Sources), and another only when it gets worse. Marked as critical when it is extreme. |
| `locate` | Switch to the automatic place and find it now (beaconDB, from the IP address; not while a VPN is on). |
| `bar` | One line of Waybar-style JSON (text and tooltip). |
| `forecast [HOURS]` | The next hours in a terminal table. |
| `record`, `score` | Store each model's predictions and the nearest airport's measurements (hourly, `yggdrasil-weather-record.timer`), and show how accurate each model has been. Once enough history exists, the models are weighted by that accuracy. |

The two timers run in people's accounts only, not in system accounts such as the login screen's.

## Sources

- Temperature: NOAA GFS, ECMWF IFS and DWD ICON through [Open-Meteo](https://open-meteo.com/) (free for
  non-commercial use, no key), plus a 30-member GFS ensemble for the spread.
- Rain by the hour: Open-Meteo's hourly precipitation, in the same request as the nowcast. All its amounts are those of the time
  before the one they stand at, so what it calls 15:00 is shown as the hour from 14:00.
- Rain nowcast: Open-Meteo's `minutely_15` precipitation. In North America that is NOAA's HRRR, in much of
  Europe the regional high-resolution models; elsewhere it is filled from the hourly global models, so it is
  coarser there. Radar extrapolation (KNMI for the Netherlands, DWD for Germany, as in
  [omarchy-weather-nowcast](https://github.com/Hizoul/omarchy-weather-nowcast), whose rain view this follows: the idea
  only, written anew here, no code taken from it, as it is GPL-3.0)
  is not used: it covers only those two countries.
- The Kp index, only while it is switched on (off by default; Settings > General > Weather): the measured and forecast values of
  NOAA's [Space Weather Prediction Center](https://www.swpc.noaa.gov/), public domain, one file that is the same for everybody, so no
  place is sent. It says how disturbed the Earth's magnetic field is, from 0 to 9. The pill shows it right of the weather, always or
  from a chosen level on; the card has it in words, with the highest of the next 24 hours.
- Official warnings: the [National Weather Service](https://www.weather.gov/documentation/services-web-api) for places in the United
  States, [Environment Canada](https://api.weather.gc.ca/collections/weather-alerts) for places in Canada, Deutscher Wetterdienst
  ([maps.dwd.de](https://maps.dwd.de)) for Germany and [GeoSphere Austria](https://openapi.hub.geosphere.at/warnapi/v1/) for Austria,
  all free and without a key. Elsewhere nobody is asked. Near the American border, from the Great Lakes east, about Vancouver Island and
  beside the south of Alaska, the American service is asked first, and the Canadian one only when it answers that the place is not its
  own. In Europe a service is asked only for a place that is certainly in its country ("Which country" below). The card shows the three
  most serious ones that are not over, in the service's words (Germany's in German); the pill gets a warning sign while a severe one is
  in force. A watch, or Germany's advance notice (VORABINFORMATION), which only says that something is possible in the coming days, stays
  on the card. Off, or only on the card: Settings > General > Weather.
  - What counts as severe: orange in Austria, red in Germany (whose orange is "markant", one step lower). Red in Austria and violet in
    Germany are extreme.
  - The texts of the two European services are [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/): the card names the service
    and says that they are shortened, the notification ends with the service's name.
- Measured temperatures: airport reports (METAR) from aviationweather.gov.

These services (all but the one for the Kp index) receive the coordinates of the place in use, rounded to two decimals (about 1 km) whichever way the place was
found, and nothing else.

## Which country

`src/country.rs` knows it without asking anybody. `data/germany.txt` and `austria.txt` (22 KB together) list the cells of
0.01 degrees, about a kilometer, that are wholly in the country, its waters to the territorial limit included. A place is rounded to two
decimals before it is sent, so all places that round to one point are one cell. Where a border goes through a cell, the cell is not in
the lists: nobody is asked there, and Settings has no choice about warnings.

They are made by `examples/cells.rs` from the official outlines, each changed into such a list. A cell has to be in the country with a
margin around it, as wide as the outline can be wrong: 0.0002 degrees (about 20 m) for Austria, 0.001 (70 to 110 m) for
Germany, whose outline is drawn for 1:250,000 and differs by more than 60 m from Austria's in one place.

| Country | From | Licence |
|---|---|---|
| Germany | © BKG (2027), VG250: `https://sgx.geodatenzentrum.de/wfs_vg250?service=WFS&version=2.0.0&request=GetFeature&typenames=vg250:vg250_sta&outputFormat=application/json&srsName=EPSG:4326&CQL_FILTER=lkz='DE'` ([its sources](https://sg.geodatenzentrum.de/web_public/gdz/datenquellen/datenquellen_vg_nuts.pdf)) | [dl-de/by-2-0](https://www.govdata.de/dl-de/by-2-0) |
| Austria | Statistik Austria, the municipalities of 1 January 2026: `https://www.statistik.gv.at/gs-open/GEODATA/ows?service=WFS&version=1.0.0&request=GetFeature&typeName=GEODATA:STATISTIK_AUSTRIA_GEM_20260101&outputFormat=application/json&srsName=EPSG:4326` | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

    cargo run --release --example cells -- Germany "VG250 (vg250_sta), © BKG 2027, dl-de/by-2-0, changed" 0.001 vg250_sta.json > data/germany.txt

## Files

- `~/.config/yggdrasil/weather.json`: the place, how it was found (`mode`: manual, timezone or auto) and units. Without
  it, the time zone's city is used and nothing is written.
- `~/.cache/yggdrasil/weather-place/changed`: written when the place or the units change. The panel watches that folder, so the pill
  follows a change made in Settings within a minute.
- `~/.local/share/yggdrasil/weather/`: recorded predictions and measurements, and `nowcast-state.json` (the
  last rain start that was announced) and `warnings-told.json` (the warnings a notification came for).
