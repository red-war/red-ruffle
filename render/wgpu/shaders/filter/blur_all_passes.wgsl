// Does all passes of a blur filter at once: first the horizontal ones, and then the vertical ones.
//
// Flash does them in turns, but that only makes a difference for how values get rounded.
// Every pass rounds down, like those of `blur.wgsl`.

struct Direction {
    // Full size of the blur kernel.
    full_size: f32,

    // The weight of the first and the last pixel.
    outer_weight: f32,

    // The number of pixels with a weight of 1 on either side of the center.
    m: u32,

    // This can be 0.
    passes: u32,
}

struct Filter {
    size: vec2<u32>,

    // The number of pixels between two rows.
    stride: u32,

    // The one of the two pictures to start with, so that the result ends up in the first one.
    first_picture: u32,

    horizontal: Direction,
    vertical: Direction,
}

@group(0) @binding(0) var texture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> filter_args: Filter;

// Two pictures. Every pass reads from one of them and writes to the other one.
@group(0) @binding(2) var<storage, read_write> pixels: array<u32>;

fn unpack(color: u32) -> vec4<f32> {
    return vec4<f32>((vec4<u32>(color) >> vec4<u32>(0u, 8u, 16u, 24u)) & vec4<u32>(255u));
}

fn pack(color: vec4<f32>) -> u32 {
    let c = vec4<u32>(color) << vec4<u32>(0u, 8u, 16u, 24u);
    return c.r | c.g | c.b | c.a;
}

// Blurs a single row or column.
fn blur_line(start: u32, step: u32, length: u32, first_picture: u32, direction: Direction) {
    let picture = filter_args.stride * filter_args.size.y;
    let last = length - 1u;
    let m = direction.m;

    for (var i = first_picture; i < first_picture + direction.passes; i++) {
        let from_start = start + (i & 1u) * picture;
        let to_start = start + (~i & 1u) * picture;

        // The outermost pixels are repeated beyond the edges.
        var left = unpack(pixels[from_start]);
        var sum = left * f32(m + 1u);
        for (var x = 1u; x <= m; x++) {
            sum += unpack(pixels[from_start + min(x, last) * step]);
        }

        for (var x = 0u; x < length; x++) {
            let right = unpack(pixels[from_start + min(x + m + 1u, last) * step]);
            let total = sum + (left + right) * direction.outer_weight;
            // The small number makes up for the imprecise division.
            pixels[to_start + x * step] = pack(total / direction.full_size + 0.0005);
            left = unpack(pixels[from_start + (max(x, m) - m) * step]);
            sum += right - left;
        }
    }
}

@compute @workgroup_size(32)
fn blur_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let y = id.x;
    if (y >= filter_args.size.y) {
        return;
    }

    let start = y * filter_args.stride;
    let first_picture = filter_args.first_picture;
    let picture = filter_args.stride * filter_args.size.y;
    for (var x = 0u; x < filter_args.size.x; x++) {
        let color = textureLoad(texture, vec2<u32>(x, y), 0);
        pixels[first_picture * picture + start + x] = pack(color * 255.0 + 0.5);
    }
    blur_line(start, 1u, filter_args.size.x, first_picture, filter_args.horizontal);
}

@compute @workgroup_size(32)
fn blur_columns(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = id.x;
    if (x >= filter_args.size.x) {
        return;
    }

    let first_picture = filter_args.first_picture + filter_args.horizontal.passes;
    blur_line(x, filter_args.stride, filter_args.size.y, first_picture, filter_args.vertical);
}
