# Notices

phone-kit is MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE). It contains no Rockstar Games or Take-Two content.

- `plugin/third_party/vise-sdk/include/vise.h` is from VISE (letilav0/VISE), MIT, see `plugin/third_party/vise-sdk/LICENSE`.
- How a script render target is put on the handset (find the phone in the hand, allocate, swap with
  `_UPDATE_RENDER_TARGET_ON_ENTITY`, give the original back) was worked out by vise-trailer and
  Palmshift (Piixell/Palmshift), both GPL-3.0. phone-kit's code for it is its own; no code was copied.
  The list of controls blocked while an app is open is the one Palmshift found.
- Money buckets (`VISE::_ADD_CASH`, the bank and wallet keys) are from VISE's Luau cookbook.
- At run time the web host uses Microsoft Edge WebView2, which is part of Windows and not shipped here.
