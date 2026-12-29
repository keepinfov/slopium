- Added `std:io:wait` readiness and binary read/write helpers with borrowed
  close-triggered cancellation and one absolute monotonic deadline. Full-range
  writes retain cumulative progress on failure without replaying sent bytes;
  empty requests do not wait, and trailing data survives HUP.
