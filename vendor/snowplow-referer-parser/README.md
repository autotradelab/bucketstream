# Referrer parser database

The `referers.yml` file comes from the
[snowplow-referer-parser](https://github.com/snowplow-referer-parser/referer-parser)
project. See its [copyright and license statement](https://github.com/snowplow-referer-parser/referer-parser#copyright-and-license)
for details about the data. The dataset is based on Matomo’s SearchEngines.php and Socials.php, copyright 2012 Matthieu Aubry, licensed under GPLv3. A copy of the GPLv3 license is included in [COPYING](COPYING).

Bucketstream reads this file at startup. Its SHA-256 is
`3ddb71dd3647d5e6474ddf737a395b96ffd3ac46d1faaddb3cab775281fb347d`.
When updating the snapshot, review the public domains before updating
`PUBLIC_RULES_SHA256` in `src/referrers.rs` to enable their favicons.
