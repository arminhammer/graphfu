Feature: Drawing what changed between two versions

  Background:
    Given a file "old.d2" containing
      """
      web -> api
      """
    And a file "new.d2" containing
      """
      web -> api
      api -> db
      """

  Scenario: The change is summarised and drawn
    When I run graphfu diff old.d2 new.d2 -o d.svg
    Then it succeeds
    And it prints "db"
    And the file "d.svg" contains "<svg"

  Scenario: The change as JSON
    When I run graphfu diff old.d2 new.d2 --format json -o d.json
    Then it succeeds
    And the file "d.json" contains "changes"

  Scenario: The change played as an animated PNG
    When I run graphfu diff old.d2 new.d2 --show animation --format apng --scale 0.5 --fps 5 -o d.png
    Then it succeeds
    And the file "d.png" is an animated PNG

  Scenario: One version is not enough
    When I run graphfu diff old.d2
    Then it fails saying "diff needs two inputs"

  Scenario: Candidates belong to layout
    When I run graphfu diff old.d2 new.d2 --candidates c
    Then it fails saying "are for `layout`"

  Scenario: Both versions must be the same kind of input
    Given a file "m.mmd" containing
      """
      flowchart LR
        a --> b
      """
    When I run graphfu diff m.mmd new.d2
    Then it fails saying "different kinds of input"
