Feature: Drawing isometric icons from the command line

  Scenario: The built-in shapes are listed
    When I run graphfu icon --list-assets
    Then it succeeds
    And it prints "kubernetes/resources/svc"

  Scenario: The embedded artwork is listed
    When I run graphfu icon --list-artwork
    Then it succeeds
    And it prints "aws/lambda"

  Scenario Outline: One icon is drawn
    When I run graphfu icon <args> -o i.svg
    Then it succeeds
    And the file "i.svg" contains "<svg"

    Examples:
      | args                                  |
      | aws/lambda                            |
      | aws/lambda cncf/argo                  |
      | aws/lambda --panel-color #336699      |
      | aws/lambda --panel-color banana       |
      | aws/lambda --shape network            |
      | --shape software-package              |
      | --shape code-storage                  |
      | --shape open-cargo                    |
      | --shape configuration                 |
      | --shape library-bundle                |
      | --shape cargo                         |
      | cncf/argo --shape software-package    |
      | --shape kubernetes/resources/svc      |

  Scenario: A stack described in JSON
    Given a file "art.svg" containing
      """
      <svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64"/></svg>
      """
    And a file "stack.json" containing
      """
      [{"artwork": "art.svg", "color": "grape", "recess_depth": 4},
       {"shape": "software-package", "artwork": "aws/lambda"},
       {"shape": "network", "artwork": "art.svg"},
       {"shape": "kubernetes/resources/svc"}]
      """
    When I run graphfu icon --icons stack.json -o i.svg
    Then it succeeds
    And the file "i.svg" contains "<svg"

  Scenario: Hosts described in JSON
    Given a file "hosts.json" containing
      """
      {"hosts": [{"kind": "server", "name": "one", "icons": [{"artwork": "aws/lambda"}]}]}
      """
    When I run graphfu icon --icons hosts.json -o i.svg
    Then it succeeds
    And the file "i.svg" contains "one"

  Scenario Outline: A bad request is explained
    Given a file "bad.json" containing
      """
      <json>
      """
    When I run graphfu icon --icons bad.json -o i.svg
    Then it fails saying "<reason>"

    Examples:
      | json                                                                          | reason                            |
      | []                                                                            | rendering bad.json                |
      | {"hosts": []}                                                                 | supply at least one host          |
      | {"hosts": [{"kind": " ", "name": "x", "icons": []}]}                          | host kind and name must have text |
      | [{}]                                                                          | supply a shape or artwork         |
      | [{"shape": "network"}]                                                        | requires artwork                  |
      | [{"shape": "network", "artwork": "aws/lambda", "recess_depth": 2}]            | applies to compute icons          |
      | [{"shape": "cargo", "recess_depth": 2}]                                       | applies to compute icons          |
      | [{"shape": "kubernetes/resources/svc", "color": "grape"}]                     | built-in geometry                 |
      | [{"artwork": "nope"}]                                                         | unknown artwork                   |

  Scenario Outline: A bad argument is explained
    When I run graphfu icon <args> -o i.svg
    Then it fails saying "<reason>"

    Examples:
      | args                                        | reason                        |
      | --shape nonsense                            | unknown shape 'nonsense'      |
      | aws/lambda --panel-color nope               | expected a palette name       |
      | aws/lambda --shape kubernetes/resources/svc | built-in variant              |
      | missing.svg                                 | opening                       |
      | --shape network                             | supply at least one icon      |
      | --shape bucket                              | supply at least one icon      |
      | --shape disk-stack                          | supply at least one icon      |

  Scenario: The output may not overwrite the input
    Given a file "art.svg" containing
      """
      <svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"/>
      """
    When I run graphfu icon art.svg -o art.svg
    Then it fails saying "choose an output path different from the input"
