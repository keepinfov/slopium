- Acquire nonblocking TCP listeners and established streams with owned
  descriptors, explicit reuse options, address queries and borrowed shutdown;
  select waiting accept/connect through `std:net:wait` with shared cancellation
  and deadlines.
