# Example plugins

Copy a folder from here into `%APPDATA%\Camel\plugins` (the Plugins page of Camel opens that folder for you) and restart
Camel. See the **Plugins** section of the main README for how to write your own.

| Folder | What it does |
|---|---|
| `prayer-times` | The five daily prayer times for a city, with the next one counted down in the closed notch, from aladhan.com. Edit `city`, `country` and `method` in `plugin.json`. |
| `calendar` | The next events of a calendar from its private `.ics` link, with the next one in the closed notch and a notice before it starts. Put your link in `url` and its host in `hosts` (`plugin.json`). Repeating events work. |
