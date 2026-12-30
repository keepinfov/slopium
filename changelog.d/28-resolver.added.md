- Resolve IPv4/IPv6 hostnames with `std:net:wait:resolve`, cancellation and one
  absolute deadline covering helper admission, launch and lookup; keep DNS and
  system error codes separate, bound published results, and reap the final
  helper explicitly during quiescence or bounded shutdown.
