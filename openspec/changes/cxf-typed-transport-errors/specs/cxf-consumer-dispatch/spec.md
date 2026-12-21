## ADDED Requirements

### Requirement: Consumer stream-failure recovery counts typed transport evidence only

The consumer SHALL drive its consecutive-failure counter (which triggers
the channel refresh, and the restart escalation when the refresh fails)
from the same typed classification as the producer: the `Unavailable`
code, or an `Internal` code with a present `std::error::Error::source()`
chain. Status message text SHALL NOT increment the counter; non-recovery
failures and successful opens SHALL reset it. The counter decision SHALL
be a pure, unit-tested function of (classification, counter) so the
threshold and reset behavior are observable independently of the live
stream loop. Stream-open `INVALID_ARGUMENT` rejection of the profile SHALL
keep its existing stop-without-reconnect behavior.

#### Scenario: Two qualifying failures trigger refresh; qualifying kinds are typed only

- **GIVEN** stream failures classified recovery-evidence by typed signals
  (`Unavailable`, or `Internal` with a local source chain)
- **WHEN** two consecutive such failures occur
- **THEN** the counter decision requests the channel refresh (escalating to
  a restart request when the refresh fails), exactly as before

#### Scenario: Transport-like text does not advance the refresh counter

- **GIVEN** stream failures carrying an `Internal` status whose message
  contains `unavailable` or `connection` but has no source chain
- **WHEN** the counter decision evaluates them
- **THEN** they reset the counter instead of advancing it, and no refresh
  is driven by the text

#### Scenario: Success resets the counter

- **GIVEN** one qualifying failure followed by a successful stream open
- **WHEN** the counter decision evaluates the success
- **THEN** the counter resets to zero

#### Scenario: Rejected profile keeps stop-without-reconnect

- **GIVEN** a bridge that answers `OpenConsumerStream` with
  `INVALID_ARGUMENT`
- **WHEN** the Rust consumer opens its stream
- **THEN** the consumer stops without reconnecting, unchanged by this
  classification
