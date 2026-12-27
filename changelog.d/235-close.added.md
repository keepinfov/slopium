- Add hosted descriptor close-once primitives and fallback cleanup that keeps
  the incoming runtime error slot and `errno`. Close failures are not retried
  against a possibly reused descriptor number; wide integers cannot truncate
  into another descriptor. These raw ABI operations do not yet introduce an
  owned Slopium resource type or change `Child` cleanup.
