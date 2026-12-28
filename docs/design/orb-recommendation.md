**Recommendation: Start with concept 1, Her, and add the transformations from concepts 3 and 4.**

The scores reflect the controller's subjective assessment of the screenshots and implementation notes for each concept. A high score doesn't automatically win. What matters is how well the concept meets the Boss's requirements.

### Base design: Concept 1, Her (The Texture of Voice)

This concept meets the most requirements the Boss set out.

- **Magic orb**: A single orb woven from threads fills the screen. The only other element is a gear icon in the corner.
- **Distinguishing the two voices**: The orb switches between teal threads for the Boss's voice and Homing threads for Velody's. The threads ripple with the sound.
- **Readability while driving**: Cream-colored cards with large numbers and bold headings stand out against the dark background, making them easy to read at a glance.
- **A persona that helps explain things**: The orb takes on a little face and floats beside the card. Its threads then form a pen that draws the line on the chart.
- **Music**: Lyrics appear in large type across the screen, with a preview of the next line.
- **Implementation cost**: Moderate. Drawing 72 threads as Bézier curves and applying blur to just one downscaled image makes this possible without shaders.

Her's weakness is that the orb always stays round. It falls short of what the Boss described as "a persona that can change shape at will."

### What to add

- **The persona from concept 3, Morph**: When the scene changes, the threads weave themselves into a different silhouette for a few seconds, then return to the orb. At Christmas, it's a snowman in a Santa hat; during music playback, headphones; on a rainy day, an umbrella; and while researching, a magnifying glass. Give each state its own expression, too: wide eyes when listening, round eyes when thinking, and a sheepish look after a mistake.
- **The swarm effect from concept 4, Swarm**: For emphasis, the threads briefly scatter into particles and then regroup. Use this when a storm starts or a congratulatory message appears.
- **The texture from concept 5, Ink**: Card borders and small icons can have a subtle hand-drawn texture. This is optional.

### Alternatives

| Desired direction | Concept to choose |
|---|---|
| More character-focused and cuter | Concept 3, Morph, or concept 5, Ink |
| More minimalist and refined | Concept 2, Living Glass |
| The most visually spectacular showcase of the technology | Concept 4, Nebula Swarm |

### Implementation order

1. The woven orb, the colors for the two voices, the little face, and the expressions for each state.
2. The shapes the orb takes on (snowman, headphones, umbrella, magnifying glass) and the chart-drawing sequence.
3. The sequence in which particles scatter and regroup.

Step 1 directly updates the orb in the current app. We can keep refining steps 2 and 3 through conversation.
