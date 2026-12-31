"""The head of Depth-Anything for a graph that is traced with one picture and used for all."""
import torch


def head(self, hidden_states: list[torch.Tensor], patch_height, patch_width) -> torch.Tensor:
    """`DepthAnythingDepthEstimationHead.forward`, but for `int()`: with it the graph keeps the size of the one picture it was traced with."""
    depth = self.conv1(hidden_states[self.head_in_index])
    depth = torch.nn.functional.interpolate(depth, (patch_height * self.patch_size, patch_width * self.patch_size), mode="bilinear", align_corners=True)
    depth = self.conv3(self.activation1(self.conv2(depth)))
    return (self.activation2(depth) * self.max_depth).squeeze(dim=1)
