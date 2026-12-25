Feature: Graph layout engine foundation
  As a developer building a pure-Rust compound orthogonal graph layout engine
  I want a format-agnostic compound IR, a D2 parser, a multi-strategy portfolio engine, and an SVG renderer
  So that complex diagrams with containers, ports, and pinned nodes lay out cleanly and can be scored by the analyzer

  @implemented
  Scenario: Parse all 18 vendored TALA preset D2 diagrams
    When I parse all 18 vendored TALA preset D2 files
    Then all 18 parsed preset documents contain non-empty nodes and edges
    And every positioning preset has pinned nodes with at least 4 in "printing-room" and at least 4 in "robot-chassis"

  @implemented
  Scenario: Parse generated multi-tier corpus D2 diagrams across all 7 archetypes
    When I generate and parse 7 multi-tier corpus D2 diagrams covering all archetypes
    Then the parsed corpus documents preserve nested containers, sql-table column ports, and class nodes

  @implemented
  Scenario: Lay out a compound graph with nested containers, explicit ports, and pinned positions
    Given a compound graph with nested containers, explicit border ports, and pinned nodes
    When I run the portfolio layout engine with default configuration
    Then the layout has 0 non-ancestor leaf node overlaps
    And every container child lies within its parent bounding box
    And every laid-out port sits on its owner node border
    And pinned nodes preserve their relative "top" and "left" offsets
    And every routed edge is orthogonal

  @implemented
  Scenario: Render laid-out D2 diagrams to SVG and score them with the analyzer
    When I lay out and render "fulcro_rad/source.d2" and "positioning/printing-room/source.d2" to SVG
    Then the analyzer detects dialect "graphfu" with positive metrics in auto mode
    And the analyzer scores both SVGs cleanly in generic mode
    And "fulcro_rad/source.d2" reports 0 edge-node overlaps and 0 label overlaps

  @implemented
  Scenario: Every layout strategy expert satisfies compound geometry and orthogonality invariants
    Given a compound graph with nested containers, explicit border ports, and pinned nodes
    When I run each explicit layout strategy expert on the compound graph
    Then every strategy expert produces 0 non-ancestor leaf overlaps, contained children, border ports, and orthogonal edges

  @implemented
  Scenario: Quality regression gates hold across representative real-world and positioning presets
    When I lay out and render presets "fulcro_rad/source.d2", "lion_reader_frontend/source.d2", "mocha_soc/source.d2", and "positioning/printing-room/source.d2"
    Then preset "fulcro_rad/source.d2" achieves at most 0 crossings, at most 0 edge-node overlaps, and at most 0 label overlaps
    And preset "lion_reader_frontend/source.d2" achieves at most 3 crossings, at most 0 edge-node overlaps, and at most 4 label overlaps
    And preset "mocha_soc/source.d2" achieves at most 3 crossings, at most 0 edge-node overlaps, and at most 1 label overlaps
    And preset "positioning/printing-room/source.d2" achieves at most 1 crossings, at most 0 edge-node overlaps, and at most 0 label overlaps

  @implemented
  Scenario Outline: Line hops bridge only clean perpendicular crossings
    Given a 400x300 canvas with a horizontal directed edge at y 150 from x 20 to x 380
    And vertical edges crossing at x "<xs>" from y 20 to y 280
    And a leaf node box "<box>"
    When I plan line hops with radius 5
    Then the horizontal edge has <hops> planned hops and the first hop points "<dir>"
    And the vertical edges have no planned hops

    Examples:
      | xs              | box                | hops | dir  | note                                  |
      | 200             | none               | 1    | up   | clean crossing                        |
      | 200             | 170,120,60,25      | 1    | down | node above forces hop below           |
      | 200             | 170,120,60,25;170,155,60,25 | 0 | none | nodes above and below block the hop |
      | 372             | none               | 0    | none | too close to arrowhead                |
      | 26              | none               | 0    | none | too close to the edge start           |
      | 200,208         | none               | 1    | up   | dense pair merges into one wide hop   |
      | 200,206,212     | none               | 1    | up   | dense triple merges into one wide hop |
      | 200,204,208,212 | none               | 1    | up   | four tracks fit in a compact arch     |
      | 200,206,212,218 | none               | 1    | up   | four-track 18px bundle merges into one arch |
      | 200,208,216,224,232,240 | none       | 1    | up   | six-track 40px bundle merges into one stadium arch |
      | 200,240         | none               | 2    | up   | spaced crossings each get a hop       |

  @implemented
  Scenario: Rendered line hops round-trip through the analyzer without costing bends or length
    Given a 400x300 canvas with a horizontal directed edge at y 150 from x 20 to x 380
    And vertical edges crossing at x "200" from y 20 to y 280
    When I render the layout to SVG with and without line hops and analyze both
    Then the hop SVG contains an arc command and reports 0 edge crossings and 1 edge hop
    And the plain SVG reports 1 edge crossing and 0 edge hops
    And both SVGs report identical bends, orthogonality, and total edge length
    And the hop SVG scores higher than the plain SVG

  @implemented
  Scenario: Line hops never lower the score of real presets
    When I lay out presets "fulcro_rad/source.d2", "mocha_soc/source.d2", and "queue_workers/source.d2" and score them with and without line hops
    Then every preset scores at least as high with line hops and reports identical bends and total edge length

  @implemented
  Scenario: Arrowheads take the colour of the edge they terminate
    Given a 400x300 canvas with a horizontal directed edge at y 150 from x 20 to x 380
    And the horizontal edge is stroked "#dc2626"
    When I render the layout to SVG with and without line hops and analyze both
    Then the edge references an arrow marker filled "#dc2626"

  @implemented
  Scenario: The portfolio ranker charges bridged crossings less than blocked crossings
    When I rank a hoppable crossing, a blocked crossing, and an uncrossed layout
    Then the rank order is uncrossed above hoppable above blocked

  @implemented
  Scenario: Racing tighter spacing scales yields denser layouts without new defects
    When I lay out presets "queue_workers/source.d2", "fulcro_rad/source.d2", and "jupyter_aws_eks/source.d2" with and without the spacing race
    Then the raced layouts have a mean canvas area at most 95 percent of the unraced layouts and no more edge-node, node, or label overlaps

  @implemented
  Scenario: Directed edges end in a straight run long enough for the arrowhead
    When I route presets "mocha_soc/source.d2", "lion_reader_frontend/source.d2", "positioning/printing-room/source.d2", and "positioning/robot-chassis/source.d2"
    Then no directed edge ends in a straight run shorter than 12 px

  @implemented
  Scenario: The spacing race adds no edge-node or collinear defects to any corpus diagram
    When I lay out every examples/diagrams corpus diagram with and without the spacing race
    Then no corpus diagram has more edge-node overlaps or collinear edge overlaps with the race than without

  @implemented
  Scenario: No corpus diagram scores below its checked-in baseline
    When I lay out and score every examples/diagrams corpus diagram
    Then no corpus diagram scores more than 1.0 points below its checked-in baseline

  @implemented
  Scenario: The engine ranker orders corpus candidates the way the analyzer scores them
    When I rank every race candidate of every examples/diagrams corpus diagram with the engine and the analyzer
    Then the engine orders at least 95.0% of the candidate pairs the analyzer separates by more than 2.0 points the same way

  @todo
  Scenario: Large nested corpus diagrams are about as compact as TALA
    When I lay out corpus diagrams "0038" and "0040" and analyze them next to the vendored TALA renders
    Then each engine canvas area and edge length ratio is within 1.3x of TALA's

  @implemented
  Scenario: Real-world nested presets match or exceed TALA compactness without defects
    When I lay out presets "queue_workers" and "jupyter_aws_eks" next to the vendored TALA renders
    Then each engine preset compactness score is at least TALA's with zero edge-node, collinear, or label overlaps

  @implemented
  Scenario: Network-simplex layering keeps a late-joining source next to its sink
    When I lay out a chain a-b-c-d-e plus a lone source x feeding e with network-simplex layering
    Then x sits in the layer directly above e and the total vertical edge span is minimal

  @implemented
  Scenario: Brandes-Koepf layered placement no longer staircases nested containers
    When I lay out corpus diagrams "0038" and "0040" with the layered strategy
    Then each layered layout has no edge-node overlaps and is narrower than its pre-audit width: "0038" 8217 px, "0040" 7949 px

  @implemented
  Scenario: Cross-hierarchy refinement reorders container children to untangle inter-container crossings
    Given two side-by-side containers with three inverted cross-container edges
    When I run the layered strategy on the compound diagram
    Then the inter-container edges have zero crossings and cross through the facing container borders

  @implemented
  Scenario: Placer assigns facing container border ports for inter-container edges
    Given two side-by-side containers with vertically offset children and a direct container edge
    When I select the portfolio layout
    Then the placer assigns facing border ports on both containers and every inter-container edge exits through the facing border

  @implemented
  Scenario: Wide parallel bundle hops render as flat-top arches and round-trip cleanly through the analyzer
    Given a 400x300 canvas with a horizontal directed edge at y 150 from x 20 to x 380
    And vertical edges crossing at x "200,208,216,224,232,240" from y 20 to y 280
    When I render the layout to SVG with and without line hops and analyze both
    Then the hop SVG contains a flat-top bridge arch and reports 0 edge crossings and 6 edge hops
    And the plain SVG reports 6 edge crossings and 0 edge hops
    And both SVGs report identical bends, orthogonality, and total edge length
    And the hop SVG scores higher than the plain SVG

  @implemented
  Scenario Outline: A high-degree implicit hub grows along its crowded flow face
    Given a "<direction>" diagram with an implicit hub connected to <targets> workers
    When I select the portfolio layout
    Then the implicit hub crowded face allows at least 14 pixel spacing per wire while its perpendicular dimension matches a plain node

    Examples:
      | direction | targets |
      | down      | 8       |
      | right     | 6       |

  @implemented
  Scenario: Planar cyclic port order and global MLCM keep unequal parallel branches crossing-free
    Given three unequal-length parallel branches feeding a reordered tall collector
    When I select the portfolio layout
    Then the collector wires arrive in monotonic physical order with 0 crossings

  @implemented
  Scenario: Short implicit neighbor connections respect per-edge bend budgets
    Given two adjacent implicit leaves with an obstacle blocking the center L-corner
    When I select the portfolio layout
    Then the connecting edge uses at most 2 bends with at least 14 px arrow run and 0 obstacle hits

  @implemented
  Scenario: Arrow-run completion lengthens tight Z-edges and two-point stubs
    Given tightly spaced leaves joined by a four-point Z edge and a two-point stub
    When I complete terminal arrow runs with minimum 14
    Then every directed edge has terminal runs at least 14 px with 0 obstacle hits

  Scenario: An off-center arrow touches the painted diamond
    Given a 300x200 canvas with a horizontal directed edge at y 75 from x 20 to x 160
    And a leaf node box "160,50,100,100"
    When I render the arrow entering the diamond
    Then its tip touches the sloping side at x 185

  Scenario: Both arrowheads fit on a short two-point connection
    Given a 100x100 canvas with a horizontal directed edge at y 30 from x 10 to x 18
    When I render the connection with arrows at both ends
    Then each arrowhead fits in half the connection

  Scenario: A self-loop uses its two named ports
    Given a 300x200 canvas with a horizontal directed edge at y 75 from x 20 to x 160
    And a leaf node box "100,50,100,100"
    When I route a self-loop between two ports on the left side
    Then the rendered loop leaves and returns at those ports

  Scenario: Reduce routed detours on the queue worker diagram
    When I lay out the queue worker diagram
    Then its directed routes spend less than 100 pixels doubling back and returning

  Scenario: A wire entering a rounded container meets the painted corner
    Given a 300x200 canvas with a horizontal directed edge at y 54 from x 20 to x 100
    And a leaf node box "100,50,100,100"
    When I render the arrow entering a container with a 10 pixel corner radius
    Then the rendered container arrow ends at x 102 and y 54

  Scenario: Repeated queue branches have predictable roles in a routed alternative
    When I collect the queue worker portfolio candidates
    Then one drawing aligns each pair of parallel tasks and repeats the service layout

  Scenario: A large multiline cylinder label clears its painted lid
    When I render a cylinder labeled Ring Buffer on two lines at 32 pixels
    Then the first line has room for its ascent below the lid

  Scenario: Queue worker edge captions clear the boxes and frame borders
    When I lay out the queue worker diagram
    Then every queue worker edge caption clears its neighboring boxes and frame borders

  Scenario: Cross-frame store connections turn in the open channel and use centered faces
    When I lay out the queue worker diagram
    Then the RabbitMQ and NATS turns lie between Service02 and the store frame
    And User03 and the Ring Buffer use the middle of their facing sides

  Scenario: Unequal split-join branches occupy parallel lanes
    Given a processing frame with one short path and one two-stage path
    When I collect its routed layout candidates
    Then a drawing centers the short path beside the two-stage lane between aligned split and join nodes

  Scenario Outline: Short named-port connections use the open space between neighbors
    Given the "<gap>" bend-budget diagram
    When I select the portfolio layout
    Then the orders row connects to the worker with <bends> bends and a clear arrow approach

    Examples:
      | gap     | bends |
      | open    | 1     |
      | blocked | 2     |

  Scenario Outline: Nested forks keep the inner paths together
    Given a frame flowing "<direction>" with a fork inside one of two branches
    When I collect its routed layout candidates
    Then a drawing aligns both fork-join pairs and keeps the inner lanes beside the outer sibling

    Examples:
      | direction |
      | down      |
      | right     |

  Scenario Outline: A pipeline keeps its parallel region between straight connections
    Given a "<direction>" pipeline with an incoming request, unequal parallel branches, and a continuation
    When I collect its routed layout candidates
    Then a drawing keeps the leads straight and centers the shorter branch beside the longer one

    Examples:
      | direction |
      | down      |
      | right     |
      | up        |
      | left      |

  Scenario Outline: Reordered worker declarations retain distinct collector lanes
    Given three parallel workers in "<scope>" with "<port>" collector ports
    When I select the portfolio layout
    Then the six wires follow the physical worker order without crossings and respect the collector port

    Examples:
      | scope | port     |
      | flat  | implicit |
      | flat  | named    |
      | frame | implicit |
      | frame | named    |
      | staggered | implicit |

  Scenario Outline: A crowded face grows along the port row
    Given an automatic rectangular hub with eight ports on its "<face>" face
    When I select the portfolio layout
    Then its port row has 20 pixel spacing and the perpendicular dimension matches a plain node

    Examples:
      | face |
      | top  |
      | left |

  Scenario: A broker fan has a candidate with clear sight lines to all workers
    Given a broker with three workers of unequal label widths in one frame
    When I collect its routed layout candidates
    Then one candidate gives every worker a separate straight vertical connection to the broker

  Scenario: HOLA packs a cyclic component independently of a detached tree
    Given a cycle with a two-step fringe and a separate three-node tree
    When I lay out both components with HOLA
    Then the cyclic component retains its standalone geometry and clears the tree

  Scenario: An independent monitor cycle shares a frame with a split-join pipeline
    Given a frame with unequal split-join branches and an independent monitor cycle
    When I collect its routed layout candidates
    Then a drawing keeps the unequal branches centered with the whole monitor cycle outside their bounds

  Scenario: Metro routing takes a diagonal through an open corner
    Given the "open" bend-budget diagram
    When I select the portfolio layout with metro routing
    Then a 45 degree segment shortens the connection and both terminal runs clear the arrowhead

  Scenario: Parallel routed tracks determine the space between sibling boxes
    Given a 400x300 canvas with a horizontal directed edge at y 150 from x 20 to x 380
    And vertical edges crossing at x "160,170,180" from y 20 to y 280
    And a leaf node box "80,50,60,180;200,50,60,180"
    Then the measured horizontal channel between the boxes requires three simultaneous tracks

  Scenario: Cycle breaking keeps a shared feedback edge as the only backward link
    Given a six-stage pipeline with several cycles closed by the same feedback link
    When I run the layered strategy on the pipeline
    Then all directed connections except the feedback link advance to a later layer

  Scenario: A wire running along a frame's title strip drops below the header
    Given a titled frame "0,0,400,300" holding leaves "a" at "40,100,60,40" and "b" at "300,100,60,40"
    And an edge from a to b routed through "70,100;70,15;330,15;330,100"
    When I clear header lanes
    Then the frame header has no edge-node hit and the edge still joins both leaves orthogonally

  @implemented
  Scenario: A lone edge between stacked boxes runs between their middles
    When I lay out the pipeline "a -> b -> c"
    Then every edge is one segment joining the middles of the faces it attaches to

  @implemented
  Scenario: A corner-squeezed edge prefers a center-to-center L-bend
    When I lay out the gallery diagram "pipeline.d2"
    Then the edge from "prod.lb" to "prod.api-2" is a center-to-center L-bend

  @implemented
  Scenario: An edge between a container and something inside it never leaves the container
    When I lay out the pipeline "box: { a; b; c; inner: { d; e } }; box -> box.a; box.b -> box; box -> box.inner.d; box.a -> box.c"
    Then every edge touching a container is one straight segment inside it

  @implemented
  Scenario: Feedback-aware stress and HOLA win cyclic corpus diagrams the classic placements lose
    When I race the portfolio on cyclic corpus diagrams "0021,0029,0030,0038"
    Then every winner is drawn by a rewritten stress expert and outranks every classic-placement candidate

  @implemented
  Scenario: Split-join regions extract cleanly despite cross-links and unrelated nodes
    Given a frame holding a split-join pipeline with cross-links and an unrelated node
    When I collect its routed layout candidates
    Then a drawing keeps the split-join lanes aligned with cross-links and unrelated nodes outside the region bounds

  @implemented
  Scenario: A flat two-sided broker fan with a continuation has straight sight lines
    Given a flat two-sided broker fan feeding three workers with a storage continuation
    When I collect its routed layout candidates
    Then one candidate widens the broker and routes every connection as a straight zero-bend segment

  @implemented
  Scenario: Multi-obstacle metro routing threads 45 degree corridors around staggered blockers
    Given staggered obstacles blocking the L-corner paths between source and destination
    When I select both orthogonal and metro portfolio layouts
    Then the metro route clears both obstacles with a 45 degree corridor, valid arrowheads, and shorter wire
