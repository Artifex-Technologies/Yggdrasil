# Weather

The pill in the top bar and its card. It comes with Labyrinth's image and is a component, so it can be removed
(`labyrinth-apps remove weather`). `packages/weather` (Rust) is a program for the bar and a library: its `ask.rs` asks the
services and keeps their answers, so an app that uses it shows the bar's numbers. It does not claim to out-forecast the
weather services. What it does is combine several independent ones, show how much they disagree, and learn from
measurements which to trust at your location.

## Which services

| Service | Used? | Why / why not |
| --- | --- | --- |
| [Open-Meteo](https://open-meteo.com/en/docs) | **Yes** | Free for non-commercial use, no key. Serves NOAA GFS, ECMWF IFS and DWD ICON, plus a 30-member ensemble and place search. Their terms are theirs; commercial use needs a paid key |
| [aviationweather.gov](https://aviationweather.gov) METAR | **Yes**, for measurements | Free, no key, worldwide airport observations; the "truth" forecasts are scored against |
| [api.weather.gov](https://www.weather.gov/documentation/services-web-api) (NWS) | **Yes**, for warnings in the US | Free, no key, public domain. Answers for one point; a place outside of the United States is refused |
| [api.weather.gc.ca](https://api.weather.gc.ca/collections/weather-alerts) (Environment Canada) | **Yes**, for warnings in Canada | Free, no key |
| [api.met.no](https://api.met.no/weatherapi/metalerts/2.0/documentation) MetAlerts (the Norwegian Meteorological Institute, MET Norway) | Not yet | Free, no key, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), answers for one point, in English. Its [terms](https://api.met.no/doc/TermsOfService) are a binding agreement that a person has to read and accept before the service is used; that has not happened yet. They also say that its logs keep the address and the place of whoever asks |
| [maps.dwd.de](https://maps.dwd.de) (Deutscher Wetterdienst) | **Yes**, for warnings in Germany | Free, no key, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Answers for the municipality around a point, in German. Floods are the states' and not in it |
| [GeoSphere Austria](https://openapi.hub.geosphere.at/warnapi/v1/) Warn API | **Yes**, for warnings in Austria | Free, no key, [CC BY 4.0](https://data.hub.geosphere.at/dataset/warnungen-v1). Answers for the municipality around a point, in English |
| [SMHI](https://www.smhi.se) (Sweden) | Not yet | Free, no key, CC BY 4.0, in English too, and every warning has an outline. But there is one file for the whole country (78 KB on a quiet day) and no question for one point, so the program has to find out by itself in which outlines a place is |
| [MeteoAlarm](https://meteoalarm.org) (Europe) | No | The warnings are free to use, its list of areas is not: no licence comes with it, and without it several countries' warnings name only codes. Its [terms](https://meteoalarm.org/en/live/page/terms-and-conditions) want what is shown to be less than five minutes old on average and never more than ten. And there is one file for each country: Germany's is 4 to 8 MB each time |
| [NOAA SWPC](https://www.swpc.noaa.gov/) | **Only when switched on** | Free, no key, public domain. The Kp index for the northern lights, measured and forecast; the file is the same for everybody, so no place is sent |
| AccuWeather, The Weather Company / Weather Channel, OpenWeather, Tomorrow.io | No | Need an account or paid key, and the free tiers are rate-limited and restrict redistribution. A `Provider` trait is where they would go if you bring a key. Not looked into in detail |

Everyone gets different numbers because the services run different models. Averaging
independent models usually beats any single one, and the *spread* between them is real
information about how uncertain the forecast is.

## What it does

- **Consensus:** the weighted mean of the three models for each hour, with their range.
- **Agreement** (high / medium / low): from how far apart the models are and how wide the
  ensemble is. The thresholds (2 and 4 degrees C) are heuristic labels, **not calibrated
  probabilities**.
- **Ensemble:** the 30-member GFS ensemble contributes the uncertainty width. It is a
  different model run from the three, so its absolute range can sit off to one side of
  their average; only its width is shown (as "+/-").
- **Official warnings** (United States, Canada, Germany and Austria): the card lists what is in force or coming, and a severe
  one comes once as a notification, also while a game runs. Settings > General > Weather has them on the card only, or off. Only the
  service of the country the place is in is asked. In Europe the computer finds that out by itself, from the countries' official
  outlines. Within about a kilometer of a border it cannot be sure: then nobody is asked and no warnings are shown (so in the center
  of Konstanz or Braunau).
- **Learning:** `yggdrasil-weather record` (hourly, via a systemd user timer) stores each
  model's predictions for the next 24 hours and the nearest station's measured
  temperature. `yggdrasil-weather score` compares them: average error and bias per model.
  A model needs at least ~24 scored predictions before its weight changes anything, and
  weights only apply when at least two models qualify. Weight = 1 / (error + 0.5),
  scaled to average 1.
- **Your place, your choice**, in Settings > General > Weather or on the card in the top bar. The time zone's main city (the default, offline), a city you
  pick (`set-location "City"` uses Open-Meteo's place search; `set-location --coords LAT LON`),
  or Automatic (`locate`): your IP address only, looked up at beaconDB, and nothing while a
  VPN is on (the address would be the VPN server's). No Wi-Fi networks or hardware IDs are
  read or sent. The weather services get the coordinates rounded to two decimals (about 1 km).
  Details: [packages/weather/README.md](../packages/weather/README.md).

## Limits, stated plainly

- The accuracy learning needs **days of recorded data** before it does anything, and
  until then models are weighted equally (the tooltip says which).
- The measured temperature comes from the **nearest airport** (within ~60 km), not your
  yard; coasts, hills and cities differ from airports.
- It scores **temperature only**. Rain chance is shown but not verified.
- The icon is a **guess from rain chance and time of day**; there is no cloud-cover data.
- The 1-hour forecast steps and "now" are matched by local time using the forecast's own
  UTC offset.
- The weighting is a simple, sensible scheme, not a proven improvement; whether it helps
  at your location is exactly what `score` will show once there is data.

## Commands

    yggdrasil-weather set-location "Your city"      # or: --coords LAT LON [NAME]
    yggdrasil-weather units metric|us
    yggdrasil-weather place                          # the place and units as JSON (Settings asks this)
    yggdrasil-weather forecast [HOURS]               # table, every 3 hours
    yggdrasil-weather bar                            # one line of Waybar JSON
    yggdrasil-weather record                         # what the hourly timer runs
    yggdrasil-weather score                          # accuracy per model

## Known limitations

Official warnings only in the United States, Canada, Germany and Austria, and no radar view. The German ones
are in German: the service has no others in what it gives for a place. A window with ten days, the northern lights and a map of the clouds is an app of its own,
[Boreas](https://github.com/Artifex-Technologies/Boreas); while it is installed the card has a button that opens it.
