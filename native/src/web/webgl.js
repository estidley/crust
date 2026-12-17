// The script side of WebGL. It only runs on pages that use WebGL, when they first do.
// `calls` has the functions from `canvas/webgl.rs`. Most go to pages as they are. The rest of
// them sort out here what they were given.
(calls, page) => {
    "use strict";
    const { drawable, owners, refuse, later } = page;
    /** Names and values, in hexadecimal. The second list is for WebGL 2 only. */
    const read = (text) => Object.fromEntries(Array.from(text.matchAll(/(\w+)\s+(-?\w+)/g), ([, name, value]) => [name, parseInt(value, 16)]));
    const first = read(`
        DEPTH_BUFFER_BIT 100 STENCIL_BUFFER_BIT 400 COLOR_BUFFER_BIT 4000 POINTS 0 LINES 1 LINE_LOOP 2 LINE_STRIP 3 TRIANGLES
        4 TRIANGLE_STRIP 5 TRIANGLE_FAN 6 ZERO 0 ONE 1 SRC_COLOR 300 ONE_MINUS_SRC_COLOR 301 SRC_ALPHA 302 ONE_MINUS_SRC_ALPHA
        303 DST_ALPHA 304 ONE_MINUS_DST_ALPHA 305 DST_COLOR 306 ONE_MINUS_DST_COLOR 307 SRC_ALPHA_SATURATE 308 FUNC_ADD 8006
        BLEND_EQUATION 8009 BLEND_EQUATION_RGB 8009 BLEND_EQUATION_ALPHA 883d FUNC_SUBTRACT 800a FUNC_REVERSE_SUBTRACT 800b
        BLEND_DST_RGB 80c8 BLEND_SRC_RGB 80c9 BLEND_DST_ALPHA 80ca BLEND_SRC_ALPHA 80cb CONSTANT_COLOR 8001
        ONE_MINUS_CONSTANT_COLOR 8002 CONSTANT_ALPHA 8003 ONE_MINUS_CONSTANT_ALPHA 8004 BLEND_COLOR 8005 ARRAY_BUFFER 8892
        ELEMENT_ARRAY_BUFFER 8893 ARRAY_BUFFER_BINDING 8894 ELEMENT_ARRAY_BUFFER_BINDING 8895 STREAM_DRAW 88e0 STATIC_DRAW
        88e4 DYNAMIC_DRAW 88e8 BUFFER_SIZE 8764 BUFFER_USAGE 8765 CURRENT_VERTEX_ATTRIB 8626 FRONT 404 BACK 405 FRONT_AND_BACK
        408 TEXTURE_2D de1 CULL_FACE b44 BLEND be2 DITHER bd0 STENCIL_TEST b90 DEPTH_TEST b71 SCISSOR_TEST c11
        POLYGON_OFFSET_FILL 8037 SAMPLE_ALPHA_TO_COVERAGE 809e SAMPLE_COVERAGE 80a0 NO_ERROR 0 INVALID_ENUM 500 INVALID_VALUE
        501 INVALID_OPERATION 502 OUT_OF_MEMORY 505 CW 900 CCW 901 LINE_WIDTH b21 ALIASED_POINT_SIZE_RANGE 846d
        ALIASED_LINE_WIDTH_RANGE 846e CULL_FACE_MODE b45 FRONT_FACE b46 DEPTH_RANGE b70 DEPTH_WRITEMASK b72 DEPTH_CLEAR_VALUE
        b73 DEPTH_FUNC b74 STENCIL_CLEAR_VALUE b91 STENCIL_FUNC b92 STENCIL_FAIL b94 STENCIL_PASS_DEPTH_FAIL b95
        STENCIL_PASS_DEPTH_PASS b96 STENCIL_REF b97 STENCIL_VALUE_MASK b93 STENCIL_WRITEMASK b98 STENCIL_BACK_FUNC 8800
        STENCIL_BACK_FAIL 8801 STENCIL_BACK_PASS_DEPTH_FAIL 8802 STENCIL_BACK_PASS_DEPTH_PASS 8803 STENCIL_BACK_REF 8ca3
        STENCIL_BACK_VALUE_MASK 8ca4 STENCIL_BACK_WRITEMASK 8ca5 VIEWPORT ba2 SCISSOR_BOX c10 COLOR_CLEAR_VALUE c22
        COLOR_WRITEMASK c23 UNPACK_ALIGNMENT cf5 PACK_ALIGNMENT d05 MAX_TEXTURE_SIZE d33 MAX_VIEWPORT_DIMS d3a SUBPIXEL_BITS
        d50 RED_BITS d52 GREEN_BITS d53 BLUE_BITS d54 ALPHA_BITS d55 DEPTH_BITS d56 STENCIL_BITS d57 POLYGON_OFFSET_UNITS 2a00
        POLYGON_OFFSET_FACTOR 8038 TEXTURE_BINDING_2D 8069 SAMPLE_BUFFERS 80a8 SAMPLES 80a9 SAMPLE_COVERAGE_VALUE 80aa
        SAMPLE_COVERAGE_INVERT 80ab COMPRESSED_TEXTURE_FORMATS 86a3 DONT_CARE 1100 FASTEST 1101 NICEST 1102
        GENERATE_MIPMAP_HINT 8192 BYTE 1400 UNSIGNED_BYTE 1401 SHORT 1402 UNSIGNED_SHORT 1403 INT 1404 UNSIGNED_INT 1405 FLOAT
        1406 DEPTH_COMPONENT 1902 ALPHA 1906 RGB 1907 RGBA 1908 LUMINANCE 1909 LUMINANCE_ALPHA 190a UNSIGNED_SHORT_4_4_4_4
        8033 UNSIGNED_SHORT_5_5_5_1 8034 UNSIGNED_SHORT_5_6_5 8363 FRAGMENT_SHADER 8b30 VERTEX_SHADER 8b31 MAX_VERTEX_ATTRIBS
        8869 MAX_VERTEX_UNIFORM_VECTORS 8dfb MAX_VARYING_VECTORS 8dfc MAX_COMBINED_TEXTURE_IMAGE_UNITS 8b4d
        MAX_VERTEX_TEXTURE_IMAGE_UNITS 8b4c MAX_TEXTURE_IMAGE_UNITS 8872 MAX_FRAGMENT_UNIFORM_VECTORS 8dfd SHADER_TYPE 8b4f
        DELETE_STATUS 8b80 LINK_STATUS 8b82 VALIDATE_STATUS 8b83 ATTACHED_SHADERS 8b85 ACTIVE_UNIFORMS 8b86 ACTIVE_ATTRIBUTES
        8b89 SHADING_LANGUAGE_VERSION 8b8c CURRENT_PROGRAM 8b8d NEVER 200 LESS 201 EQUAL 202 LEQUAL 203 GREATER 204 NOTEQUAL
        205 GEQUAL 206 ALWAYS 207 KEEP 1e00 REPLACE 1e01 INCR 1e02 DECR 1e03 INVERT 150a INCR_WRAP 8507 DECR_WRAP 8508 VENDOR
        1f00 RENDERER 1f01 VERSION 1f02 NEAREST 2600 LINEAR 2601 NEAREST_MIPMAP_NEAREST 2700 LINEAR_MIPMAP_NEAREST 2701
        NEAREST_MIPMAP_LINEAR 2702 LINEAR_MIPMAP_LINEAR 2703 TEXTURE_MAG_FILTER 2800 TEXTURE_MIN_FILTER 2801 TEXTURE_WRAP_S
        2802 TEXTURE_WRAP_T 2803 TEXTURE 1702 TEXTURE_CUBE_MAP 8513 TEXTURE_BINDING_CUBE_MAP 8514 TEXTURE_CUBE_MAP_POSITIVE_X
        8515 TEXTURE_CUBE_MAP_NEGATIVE_X 8516 TEXTURE_CUBE_MAP_POSITIVE_Y 8517 TEXTURE_CUBE_MAP_NEGATIVE_Y 8518
        TEXTURE_CUBE_MAP_POSITIVE_Z 8519 TEXTURE_CUBE_MAP_NEGATIVE_Z 851a MAX_CUBE_MAP_TEXTURE_SIZE 851c TEXTURE0 84c0
        TEXTURE1 84c1 TEXTURE2 84c2 TEXTURE3 84c3 TEXTURE4 84c4 TEXTURE5 84c5 TEXTURE6 84c6 TEXTURE7 84c7 TEXTURE8 84c8
        TEXTURE9 84c9 TEXTURE10 84ca TEXTURE11 84cb TEXTURE12 84cc TEXTURE13 84cd TEXTURE14 84ce TEXTURE15 84cf TEXTURE16 84d0
        TEXTURE17 84d1 TEXTURE18 84d2 TEXTURE19 84d3 TEXTURE20 84d4 TEXTURE21 84d5 TEXTURE22 84d6 TEXTURE23 84d7 TEXTURE24
        84d8 TEXTURE25 84d9 TEXTURE26 84da TEXTURE27 84db TEXTURE28 84dc TEXTURE29 84dd TEXTURE30 84de TEXTURE31 84df
        ACTIVE_TEXTURE 84e0 REPEAT 2901 CLAMP_TO_EDGE 812f MIRRORED_REPEAT 8370 FLOAT_VEC2 8b50 FLOAT_VEC3 8b51 FLOAT_VEC4
        8b52 INT_VEC2 8b53 INT_VEC3 8b54 INT_VEC4 8b55 BOOL 8b56 BOOL_VEC2 8b57 BOOL_VEC3 8b58 BOOL_VEC4 8b59 FLOAT_MAT2 8b5a
        FLOAT_MAT3 8b5b FLOAT_MAT4 8b5c SAMPLER_2D 8b5e SAMPLER_CUBE 8b60 VERTEX_ATTRIB_ARRAY_ENABLED 8622
        VERTEX_ATTRIB_ARRAY_SIZE 8623 VERTEX_ATTRIB_ARRAY_STRIDE 8624 VERTEX_ATTRIB_ARRAY_TYPE 8625
        VERTEX_ATTRIB_ARRAY_NORMALIZED 886a VERTEX_ATTRIB_ARRAY_POINTER 8645 VERTEX_ATTRIB_ARRAY_BUFFER_BINDING 889f
        IMPLEMENTATION_COLOR_READ_TYPE 8b9a IMPLEMENTATION_COLOR_READ_FORMAT 8b9b COMPILE_STATUS 8b81 LOW_FLOAT 8df0
        MEDIUM_FLOAT 8df1 HIGH_FLOAT 8df2 LOW_INT 8df3 MEDIUM_INT 8df4 HIGH_INT 8df5 FRAMEBUFFER 8d40 RENDERBUFFER 8d41 RGBA4
        8056 RGB5_A1 8057 RGB565 8d62 DEPTH_COMPONENT16 81a5 STENCIL_INDEX8 8d48 DEPTH_STENCIL 84f9 RENDERBUFFER_WIDTH 8d42
        RENDERBUFFER_HEIGHT 8d43 RENDERBUFFER_INTERNAL_FORMAT 8d44 RENDERBUFFER_RED_SIZE 8d50 RENDERBUFFER_GREEN_SIZE 8d51
        RENDERBUFFER_BLUE_SIZE 8d52 RENDERBUFFER_ALPHA_SIZE 8d53 RENDERBUFFER_DEPTH_SIZE 8d54 RENDERBUFFER_STENCIL_SIZE 8d55
        FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE 8cd0 FRAMEBUFFER_ATTACHMENT_OBJECT_NAME 8cd1 FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL
        8cd2 FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE 8cd3 COLOR_ATTACHMENT0 8ce0 DEPTH_ATTACHMENT 8d00 STENCIL_ATTACHMENT
        8d20 DEPTH_STENCIL_ATTACHMENT 821a NONE 0 FRAMEBUFFER_COMPLETE 8cd5 FRAMEBUFFER_INCOMPLETE_ATTACHMENT 8cd6
        FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT 8cd7 FRAMEBUFFER_INCOMPLETE_DIMENSIONS 8cd9 FRAMEBUFFER_UNSUPPORTED 8cdd
        FRAMEBUFFER_BINDING 8ca6 RENDERBUFFER_BINDING 8ca7 MAX_RENDERBUFFER_SIZE 84e8 INVALID_FRAMEBUFFER_OPERATION 506
        UNPACK_FLIP_Y_WEBGL 9240 UNPACK_PREMULTIPLY_ALPHA_WEBGL 9241 CONTEXT_LOST_WEBGL 9242
        UNPACK_COLORSPACE_CONVERSION_WEBGL 9243 BROWSER_DEFAULT_WEBGL 9244 RGB8 8051 RGBA8 8058`);
    const second = read(`
        READ_BUFFER c02 UNPACK_ROW_LENGTH cf2 UNPACK_SKIP_ROWS cf3 UNPACK_SKIP_PIXELS cf4 PACK_ROW_LENGTH d02 PACK_SKIP_ROWS
        d03 PACK_SKIP_PIXELS d04 COLOR 1800 DEPTH 1801 STENCIL 1802 RED 1903 RGB10_A2 8059 TEXTURE_BINDING_3D 806a
        UNPACK_SKIP_IMAGES 806d UNPACK_IMAGE_HEIGHT 806e TEXTURE_3D 806f TEXTURE_WRAP_R 8072 MAX_3D_TEXTURE_SIZE 8073
        UNSIGNED_INT_2_10_10_10_REV 8368 MAX_ELEMENTS_VERTICES 80e8 MAX_ELEMENTS_INDICES 80e9 TEXTURE_MIN_LOD 813a
        TEXTURE_MAX_LOD 813b TEXTURE_BASE_LEVEL 813c TEXTURE_MAX_LEVEL 813d MIN 8007 MAX 8008 DEPTH_COMPONENT24 81a6
        MAX_TEXTURE_LOD_BIAS 84fd TEXTURE_COMPARE_MODE 884c TEXTURE_COMPARE_FUNC 884d CURRENT_QUERY 8865 QUERY_RESULT 8866
        QUERY_RESULT_AVAILABLE 8867 STREAM_READ 88e1 STREAM_COPY 88e2 STATIC_READ 88e5 STATIC_COPY 88e6 DYNAMIC_READ 88e9
        DYNAMIC_COPY 88ea MAX_DRAW_BUFFERS 8824 DRAW_BUFFER0 8825 DRAW_BUFFER1 8826 DRAW_BUFFER2 8827 DRAW_BUFFER3 8828
        DRAW_BUFFER4 8829 DRAW_BUFFER5 882a DRAW_BUFFER6 882b DRAW_BUFFER7 882c DRAW_BUFFER8 882d DRAW_BUFFER9 882e
        DRAW_BUFFER10 882f DRAW_BUFFER11 8830 DRAW_BUFFER12 8831 DRAW_BUFFER13 8832 DRAW_BUFFER14 8833 DRAW_BUFFER15 8834
        MAX_FRAGMENT_UNIFORM_COMPONENTS 8b49 MAX_VERTEX_UNIFORM_COMPONENTS 8b4a SAMPLER_3D 8b5f SAMPLER_2D_SHADOW 8b62
        FRAGMENT_SHADER_DERIVATIVE_HINT 8b8b PIXEL_PACK_BUFFER 88eb PIXEL_UNPACK_BUFFER 88ec PIXEL_PACK_BUFFER_BINDING 88ed
        PIXEL_UNPACK_BUFFER_BINDING 88ef FLOAT_MAT2x3 8b65 FLOAT_MAT2x4 8b66 FLOAT_MAT3x2 8b67 FLOAT_MAT3x4 8b68 FLOAT_MAT4x2
        8b69 FLOAT_MAT4x3 8b6a SRGB 8c40 SRGB8 8c41 SRGB8_ALPHA8 8c43 COMPARE_REF_TO_TEXTURE 884e RGBA32F 8814 RGB32F 8815
        RGBA16F 881a RGB16F 881b VERTEX_ATTRIB_ARRAY_INTEGER 88fd MAX_ARRAY_TEXTURE_LAYERS 88ff MIN_PROGRAM_TEXEL_OFFSET 8904
        MAX_PROGRAM_TEXEL_OFFSET 8905 MAX_VARYING_COMPONENTS 8b4b TEXTURE_2D_ARRAY 8c1a TEXTURE_BINDING_2D_ARRAY 8c1d
        R11F_G11F_B10F 8c3a UNSIGNED_INT_10F_11F_11F_REV 8c3b RGB9_E5 8c3d UNSIGNED_INT_5_9_9_9_REV 8c3e
        TRANSFORM_FEEDBACK_BUFFER_MODE 8c7f MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS 8c80 TRANSFORM_FEEDBACK_VARYINGS 8c83
        TRANSFORM_FEEDBACK_BUFFER_START 8c84 TRANSFORM_FEEDBACK_BUFFER_SIZE 8c85 TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN 8c88
        RASTERIZER_DISCARD 8c89 MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS 8c8a MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS
        8c8b INTERLEAVED_ATTRIBS 8c8c SEPARATE_ATTRIBS 8c8d TRANSFORM_FEEDBACK_BUFFER 8c8e TRANSFORM_FEEDBACK_BUFFER_BINDING
        8c8f RGBA32UI 8d70 RGB32UI 8d71 RGBA16UI 8d76 RGB16UI 8d77 RGBA8UI 8d7c RGB8UI 8d7d RGBA32I 8d82 RGB32I 8d83 RGBA16I
        8d88 RGB16I 8d89 RGBA8I 8d8e RGB8I 8d8f RED_INTEGER 8d94 RGB_INTEGER 8d98 RGBA_INTEGER 8d99 SAMPLER_2D_ARRAY 8dc1
        SAMPLER_2D_ARRAY_SHADOW 8dc4 SAMPLER_CUBE_SHADOW 8dc5 UNSIGNED_INT_VEC2 8dc6 UNSIGNED_INT_VEC3 8dc7 UNSIGNED_INT_VEC4
        8dc8 INT_SAMPLER_2D 8dca INT_SAMPLER_3D 8dcb INT_SAMPLER_CUBE 8dcc INT_SAMPLER_2D_ARRAY 8dcf UNSIGNED_INT_SAMPLER_2D
        8dd2 UNSIGNED_INT_SAMPLER_3D 8dd3 UNSIGNED_INT_SAMPLER_CUBE 8dd4 UNSIGNED_INT_SAMPLER_2D_ARRAY 8dd7 DEPTH_COMPONENT32F
        8cac DEPTH32F_STENCIL8 8cad FLOAT_32_UNSIGNED_INT_24_8_REV 8dad FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING 8210
        FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE 8211 FRAMEBUFFER_ATTACHMENT_RED_SIZE 8212 FRAMEBUFFER_ATTACHMENT_GREEN_SIZE 8213
        FRAMEBUFFER_ATTACHMENT_BLUE_SIZE 8214 FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE 8215 FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE 8216
        FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE 8217 FRAMEBUFFER_DEFAULT 8218 UNSIGNED_INT_24_8 84fa DEPTH24_STENCIL8 88f0
        UNSIGNED_NORMALIZED 8c17 DRAW_FRAMEBUFFER_BINDING 8ca6 READ_FRAMEBUFFER 8ca8 DRAW_FRAMEBUFFER 8ca9
        READ_FRAMEBUFFER_BINDING 8caa RENDERBUFFER_SAMPLES 8cab FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER 8cd4
        MAX_COLOR_ATTACHMENTS 8cdf COLOR_ATTACHMENT1 8ce1 COLOR_ATTACHMENT2 8ce2 COLOR_ATTACHMENT3 8ce3 COLOR_ATTACHMENT4 8ce4
        COLOR_ATTACHMENT5 8ce5 COLOR_ATTACHMENT6 8ce6 COLOR_ATTACHMENT7 8ce7 COLOR_ATTACHMENT8 8ce8 COLOR_ATTACHMENT9 8ce9
        COLOR_ATTACHMENT10 8cea COLOR_ATTACHMENT11 8ceb COLOR_ATTACHMENT12 8cec COLOR_ATTACHMENT13 8ced COLOR_ATTACHMENT14
        8cee COLOR_ATTACHMENT15 8cef FRAMEBUFFER_INCOMPLETE_MULTISAMPLE 8d56 MAX_SAMPLES 8d57 HALF_FLOAT 140b RG 8227
        RG_INTEGER 8228 R8 8229 RG8 822b R16F 822d R32F 822e RG16F 822f RG32F 8230 R8I 8231 R8UI 8232 R16I 8233 R16UI 8234
        R32I 8235 R32UI 8236 RG8I 8237 RG8UI 8238 RG16I 8239 RG16UI 823a RG32I 823b RG32UI 823c VERTEX_ARRAY_BINDING 85b5
        R8_SNORM 8f94 RG8_SNORM 8f95 RGB8_SNORM 8f96 RGBA8_SNORM 8f97 SIGNED_NORMALIZED 8f9c COPY_READ_BUFFER 8f36
        COPY_WRITE_BUFFER 8f37 COPY_READ_BUFFER_BINDING 8f36 COPY_WRITE_BUFFER_BINDING 8f37 UNIFORM_BUFFER 8a11
        UNIFORM_BUFFER_BINDING 8a28 UNIFORM_BUFFER_START 8a29 UNIFORM_BUFFER_SIZE 8a2a MAX_VERTEX_UNIFORM_BLOCKS 8a2b
        MAX_FRAGMENT_UNIFORM_BLOCKS 8a2d MAX_COMBINED_UNIFORM_BLOCKS 8a2e MAX_UNIFORM_BUFFER_BINDINGS 8a2f
        MAX_UNIFORM_BLOCK_SIZE 8a30 MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS 8a31 MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS 8a33
        UNIFORM_BUFFER_OFFSET_ALIGNMENT 8a34 ACTIVE_UNIFORM_BLOCKS 8a36 UNIFORM_TYPE 8a37 UNIFORM_SIZE 8a38
        UNIFORM_BLOCK_INDEX 8a3a UNIFORM_OFFSET 8a3b UNIFORM_ARRAY_STRIDE 8a3c UNIFORM_MATRIX_STRIDE 8a3d UNIFORM_IS_ROW_MAJOR
        8a3e UNIFORM_BLOCK_BINDING 8a3f UNIFORM_BLOCK_DATA_SIZE 8a40 UNIFORM_BLOCK_ACTIVE_UNIFORMS 8a42
        UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES 8a43 UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER 8a44
        UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER 8a46 INVALID_INDEX ffffffff MAX_VERTEX_OUTPUT_COMPONENTS 9122
        MAX_FRAGMENT_INPUT_COMPONENTS 9125 MAX_SERVER_WAIT_TIMEOUT 9111 OBJECT_TYPE 9112 SYNC_CONDITION 9113 SYNC_STATUS 9114
        SYNC_FLAGS 9115 SYNC_FENCE 9116 SYNC_GPU_COMMANDS_COMPLETE 9117 UNSIGNALED 9118 SIGNALED 9119 ALREADY_SIGNALED 911a
        TIMEOUT_EXPIRED 911b CONDITION_SATISFIED 911c WAIT_FAILED 911d SYNC_FLUSH_COMMANDS_BIT 1 VERTEX_ATTRIB_ARRAY_DIVISOR
        88fe ANY_SAMPLES_PASSED 8c2f ANY_SAMPLES_PASSED_CONSERVATIVE 8d6a SAMPLER_BINDING 8919 RGB10_A2UI 906f
        INT_2_10_10_10_REV 8d9f TRANSFORM_FEEDBACK 8e22 TRANSFORM_FEEDBACK_PAUSED 8e23 TRANSFORM_FEEDBACK_ACTIVE 8e24
        TRANSFORM_FEEDBACK_BINDING 8e25 TEXTURE_IMMUTABLE_FORMAT 912f MAX_ELEMENT_INDEX 8d6b TEXTURE_IMMUTABLE_LEVELS 82df
        TIMEOUT_IGNORED -1 MAX_CLIENT_WAIT_TIMEOUT_WEBGL 9247`);
    const is = { ...first, ...second };

    const named = (name, made) => {
        Object.defineProperty(made, "name", { value: name });
        Object.defineProperty(made.prototype, Symbol.toStringTag, { value: name, configurable: true });
        return made;
    };
    const interfaces = { WebGLObject: named("WebGLObject", class { constructor() { refuse(); } }) };
    // In the order in which `canvas/webgl.rs` counts them.
    const kinds = {};
    const [buffer, texture, frame, render, program, , vertices, sampler, , feedback] = [
        "Buffer", "Texture", "Framebuffer", "Renderbuffer", "Program", "Shader", "VertexArrayObject", "Sampler", "Query",
        "TransformFeedback",
    ].map((name, at) => {
        const made = interfaces[`WebGL${name}`] = named(`WebGL${name}`, class extends interfaces.WebGLObject {});
        kinds[at] = made.prototype;
        return at;
    });
    interfaces.WebGLUniformLocation = named("WebGLUniformLocation", class { constructor() { refuse(); } });
    kinds.place = interfaces.WebGLUniformLocation.prototype;
    const facts = (name, fields) => {
        const made = interfaces[name] = named(name, class { constructor() { refuse(); } });
        const values = new WeakMap();
        fields.forEach((field, at) => Object.defineProperty(made.prototype, field, {
            get() { return values.get(this)[at]; }, configurable: true, enumerable: true,
        }));
        return (given) => {
            const fact = Object.create(made.prototype);
            values.set(fact, given);
            return fact;
        };
    };
    const activeInfo = facts("WebGLActiveInfo", ["size", "type", "name"]);
    const precisionFormat = facts("WebGLShaderPrecisionFormat", ["rangeMin", "rangeMax", "precision"]);
    const newSync = facts("WebGLSync", []);
    interfaces.WebGLContextEvent = named("WebGLContextEvent", class extends Event {
        #message;
        constructor(type, options = {}) {
            super(type, options);
            this.#message = String(options.statusMessage ?? "");
        }
        get statusMessage() { return this.#message; }
    });

    /** What is known about contexts, shaders, programs, places of uniforms, and syncs. */
    const own = new WeakMap();
    const shaders = new WeakMap();
    const programs = new WeakMap();
    const places = new WeakMap();
    const syncs = new WeakMap();
    /** Queries that ended in the turn of the page that still runs. */
    const young = new WeakSet();
    const fail = (gl, error, result = null) => {
        calls.fail.call(gl, error);
        return result;
    };
    const ask = (gl, what, count = 1, whole = true) => calls.numbers.call(gl, what, count, whole);
    /** Whether the page draws on the canvas, and not on a framebuffer of its own. */
    const onCanvas = (gl, reads) => !calls.bound.call(gl, reads ? is.READ_FRAMEBUFFER_BINDING : is.FRAMEBUFFER_BINDING, frame);

    // --- Questions with many answers ---
    const questions = new Map();
    const onlySecond = new Set();
    const sort = (names, answer, later = false) => names.trim().split(/\s+/).forEach((name) => {
        questions.set(is[name], answer);
        if (later) onlySecond.add(is[name]);
    });
    const whole = (gl, what) => ask(gl, what)[0];
    const yes = (gl, what) => ask(gl, what)[0] !== 0;
    const fraction = (gl, what) => ask(gl, what, 1, false)[0];
    const mask = (gl, what) => ask(gl, what)[0] >>> 0;
    const thing = (kind) => (gl, what) => calls.bound.call(gl, what, kind);
    const several = (List, count, isWhole = false) => (gl, what) => new List(ask(gl, what, count, isWhole));
    const bits = (wish) => (gl, what) => (onCanvas(gl) && !own.get(gl).wishes[wish] ? 0 : whole(gl, what));
    sort(`ACTIVE_TEXTURE BLEND_DST_ALPHA BLEND_DST_RGB BLEND_EQUATION BLEND_EQUATION_ALPHA BLEND_SRC_ALPHA BLEND_SRC_RGB
        BLUE_BITS CULL_FACE_MODE DEPTH_FUNC FRONT_FACE GENERATE_MIPMAP_HINT GREEN_BITS MAX_COMBINED_TEXTURE_IMAGE_UNITS
        MAX_CUBE_MAP_TEXTURE_SIZE MAX_FRAGMENT_UNIFORM_VECTORS MAX_RENDERBUFFER_SIZE MAX_TEXTURE_IMAGE_UNITS MAX_TEXTURE_SIZE
        MAX_VARYING_VECTORS MAX_VERTEX_TEXTURE_IMAGE_UNITS MAX_VERTEX_UNIFORM_VECTORS PACK_ALIGNMENT RED_BITS SAMPLE_BUFFERS
        SAMPLES STENCIL_BACK_FAIL STENCIL_BACK_FUNC STENCIL_BACK_PASS_DEPTH_FAIL STENCIL_BACK_PASS_DEPTH_PASS STENCIL_BACK_REF
        STENCIL_CLEAR_VALUE STENCIL_FAIL STENCIL_FUNC STENCIL_PASS_DEPTH_FAIL STENCIL_PASS_DEPTH_PASS STENCIL_REF SUBPIXEL_BITS
        UNPACK_ALIGNMENT`, whole);
    sort(`FRAGMENT_SHADER_DERIVATIVE_HINT MAX_3D_TEXTURE_SIZE MAX_ARRAY_TEXTURE_LAYERS MAX_COLOR_ATTACHMENTS
        MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS MAX_COMBINED_UNIFORM_BLOCKS MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS
        MAX_DRAW_BUFFERS MAX_ELEMENT_INDEX MAX_ELEMENTS_INDICES MAX_ELEMENTS_VERTICES MAX_FRAGMENT_INPUT_COMPONENTS
        MAX_FRAGMENT_UNIFORM_BLOCKS MAX_FRAGMENT_UNIFORM_COMPONENTS MAX_PROGRAM_TEXEL_OFFSET MAX_SAMPLES
        MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS
        MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS MAX_UNIFORM_BLOCK_SIZE MAX_UNIFORM_BUFFER_BINDINGS MAX_VARYING_COMPONENTS
        MAX_VERTEX_OUTPUT_COMPONENTS MAX_VERTEX_UNIFORM_BLOCKS MAX_VERTEX_UNIFORM_COMPONENTS MIN_PROGRAM_TEXEL_OFFSET
        PACK_ROW_LENGTH PACK_SKIP_PIXELS PACK_SKIP_ROWS UNIFORM_BUFFER_OFFSET_ALIGNMENT UNPACK_IMAGE_HEIGHT UNPACK_ROW_LENGTH
        UNPACK_SKIP_IMAGES UNPACK_SKIP_PIXELS UNPACK_SKIP_ROWS`, whole, true);
    sort("STENCIL_BACK_VALUE_MASK STENCIL_BACK_WRITEMASK STENCIL_VALUE_MASK STENCIL_WRITEMASK", mask);
    sort(`BLEND CULL_FACE DEPTH_TEST DEPTH_WRITEMASK DITHER POLYGON_OFFSET_FILL SAMPLE_ALPHA_TO_COVERAGE SAMPLE_COVERAGE
        SAMPLE_COVERAGE_INVERT SCISSOR_TEST STENCIL_TEST`, yes);
    sort("RASTERIZER_DISCARD TRANSFORM_FEEDBACK_ACTIVE TRANSFORM_FEEDBACK_PAUSED", yes, true);
    sort("DEPTH_CLEAR_VALUE LINE_WIDTH POLYGON_OFFSET_FACTOR POLYGON_OFFSET_UNITS SAMPLE_COVERAGE_VALUE", fraction);
    sort("MAX_TEXTURE_LOD_BIAS", fraction, true);
    sort("ALIASED_LINE_WIDTH_RANGE ALIASED_POINT_SIZE_RANGE DEPTH_RANGE", several(Float32Array, 2));
    sort("BLEND_COLOR COLOR_CLEAR_VALUE", several(Float32Array, 4));
    sort("MAX_VIEWPORT_DIMS", several(Int32Array, 2, true));
    sort("SCISSOR_BOX VIEWPORT", several(Int32Array, 4, true));
    sort("ARRAY_BUFFER_BINDING ELEMENT_ARRAY_BUFFER_BINDING", thing(buffer));
    sort(`COPY_READ_BUFFER_BINDING COPY_WRITE_BUFFER_BINDING PIXEL_PACK_BUFFER_BINDING PIXEL_UNPACK_BUFFER_BINDING
        TRANSFORM_FEEDBACK_BUFFER_BINDING UNIFORM_BUFFER_BINDING`, thing(buffer), true);
    sort("TEXTURE_BINDING_2D TEXTURE_BINDING_CUBE_MAP", thing(texture));
    sort("TEXTURE_BINDING_3D TEXTURE_BINDING_2D_ARRAY", thing(texture), true);
    sort("FRAMEBUFFER_BINDING", thing(frame));
    sort("READ_FRAMEBUFFER_BINDING", thing(frame), true);
    sort("RENDERBUFFER_BINDING", thing(render));
    sort("CURRENT_PROGRAM", thing(program));
    sort("VERTEX_ARRAY_BINDING", thing(vertices), true);
    sort("SAMPLER_BINDING", thing(sampler), true);
    sort("TRANSFORM_FEEDBACK_BINDING", thing(feedback), true);
    sort("ALPHA_BITS", bits("alpha"));
    sort("DEPTH_BITS", bits("depth"));
    sort("STENCIL_BITS", bits("stencil"));
    sort("COLOR_WRITEMASK", (gl, what) => ask(gl, what, 4).map(Boolean));
    sort("COMPRESSED_TEXTURE_FORMATS", () => new Uint32Array(0));
    sort("MAX_VERTEX_ATTRIBS", (gl, what) => Math.min(32, whole(gl, what)));
    sort("MAX_CLIENT_WAIT_TIMEOUT_WEBGL MAX_SERVER_WAIT_TIMEOUT", () => 0, true);
    sort("UNPACK_FLIP_Y_WEBGL", (gl) => own.get(gl).flips);
    sort("UNPACK_PREMULTIPLY_ALPHA_WEBGL", (gl) => own.get(gl).multiplies);
    sort("UNPACK_COLORSPACE_CONVERSION_WEBGL", (gl) => own.get(gl).converts);
    sort("IMPLEMENTATION_COLOR_READ_FORMAT", (gl, what) => (onCanvas(gl, true) ? is.RGBA : whole(gl, what)));
    sort("IMPLEMENTATION_COLOR_READ_TYPE", (gl, what) => (onCanvas(gl, true) ? is.UNSIGNED_BYTE : whole(gl, what)));
    sort("VENDOR RENDERER", () => "Crust");
    sort("VERSION", (gl) => (own.get(gl).second ? "WebGL 2.0" : "WebGL 1.0"));
    sort("SHADING_LANGUAGE_VERSION", (gl) => (own.get(gl).second ? "WebGL GLSL ES 3.00" : "WebGL GLSL ES 1.0"));
    /** The canvas has one color, which the driver counts like those of a framebuffer. */
    const colorOf = (gl, what, reads) => {
        const color = whole(gl, what);
        return onCanvas(gl, reads) && color === is.COLOR_ATTACHMENT0 ? is.BACK : color;
    };
    const drawsTo = Array.from({ length: 16 }, (_, at) => `DRAW_BUFFER${at}`).join(" ");
    sort(drawsTo, (gl, what) => colorOf(gl, what, false), true);
    sort("READ_BUFFER", (gl, what) => colorOf(gl, what, true), true);

    // --- Extensions ---
    const members = (functions, constants = {}) => (gl) => {
        const made = {};
        for (const [name, value] of Object.entries(constants)) Object.defineProperty(made, name, { value, enumerable: true });
        for (const [name, call] of Object.entries(functions)) {
            Object.defineProperty(made, name, { value: (...given) => call.apply(gl, given), writable: true, configurable: true, enumerable: true });
        }
        return made;
    };
    const none = members({});
    const colorParts = { FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT: 0x8211, UNSIGNED_NORMALIZED_EXT: 0x8c17 };
    const halfColors = ["GL_EXT_color_buffer_half_float", members({}, { RGBA16F_EXT: 0x881a, RGB16F_EXT: 0x881b, ...colorParts })];
    const filters = ["GL_EXT_texture_filter_anisotropic", members({}, { TEXTURE_MAX_ANISOTROPY_EXT: 0x84fe, MAX_TEXTURE_MAX_ANISOTROPY_EXT: 0x84ff })];
    const numbered = (name, start) => Object.fromEntries(Array.from({ length: 16 }, (_, at) => [`${name}${at}_WEBGL`, start + at]));
    function drawBuffers(given) {
        const parts = Array.from(given, Number);
        const canvas = onCanvas(this);
        const allowed = canvas ? parts.length === 1 && (parts[0] === is.BACK || parts[0] === is.NONE)
            : parts.every((part, at) => part === is.NONE || part === is.COLOR_ATTACHMENT0 + at);
        if (!allowed) return fail(this, is.INVALID_OPERATION, undefined);
        calls.drawInto.call(this, canvas ? parts.map((part) => (part === is.BACK ? is.COLOR_ATTACHMENT0 : part)) : parts);
    }
    /** What the driver has to have (one of them is enough), and what pages get. These are part of WebGL 2 already, or work the same in both. */
    const extensions = {
        ANGLE_instanced_arrays: ["", members({
            drawArraysInstancedANGLE: calls.drawArraysInstanced, drawElementsInstancedANGLE: calls.drawElementsInstanced,
            vertexAttribDivisorANGLE: calls.vertexAttribDivisor,
        }, { VERTEX_ATTRIB_ARRAY_DIVISOR_ANGLE: 0x88fe })],
        EXT_blend_minmax: ["", members({}, { MIN_EXT: 0x8007, MAX_EXT: 0x8008 })],
        EXT_color_buffer_half_float: halfColors,
        EXT_float_blend: ["GL_EXT_float_blend", none],
        EXT_frag_depth: ["GL_EXT_frag_depth", none],
        EXT_shader_texture_lod: ["GL_EXT_shader_texture_lod", none],
        EXT_texture_filter_anisotropic: filters,
        OES_element_index_uint: ["", none],
        OES_fbo_render_mipmap: ["", none],
        OES_standard_derivatives: ["GL_OES_standard_derivatives", members({}, { FRAGMENT_SHADER_DERIVATIVE_HINT_OES: 0x8b8b })],
        OES_texture_float: ["", none],
        OES_texture_float_linear: ["GL_OES_texture_float_linear", none],
        OES_texture_half_float: ["", members({}, { HALF_FLOAT_OES: 0x8d61 })],
        OES_texture_half_float_linear: ["", none],
        OES_vertex_array_object: ["", members({
            createVertexArrayOES: calls.createVertexArray, deleteVertexArrayOES: calls.deleteVertexArray,
            isVertexArrayOES: calls.isVertexArray, bindVertexArrayOES: calls.bindVertexArray,
        }, { VERTEX_ARRAY_BINDING_OES: 0x85b5 })],
        WEBGL_color_buffer_float: ["GL_EXT_color_buffer_float", members({}, { RGBA32F_EXT: 0x8814, ...colorParts })],
        WEBGL_depth_texture: ["", members({}, { UNSIGNED_INT_24_8_WEBGL: 0x84fa })],
        WEBGL_draw_buffers: ["GL_EXT_draw_buffers GL_NV_draw_buffers", members({ drawBuffersWEBGL: drawBuffers }, {
            ...numbered("COLOR_ATTACHMENT", 0x8ce0), ...numbered("DRAW_BUFFER", 0x8825),
            MAX_COLOR_ATTACHMENTS_WEBGL: 0x8cdf, MAX_DRAW_BUFFERS_WEBGL: 0x8824,
        })],
    };
    const laterExtensions = {
        EXT_color_buffer_float: ["GL_EXT_color_buffer_float", none],
        EXT_color_buffer_half_float: halfColors,
        EXT_float_blend: extensions.EXT_float_blend,
        EXT_texture_filter_anisotropic: filters,
        OES_texture_float_linear: extensions.OES_texture_float_linear,
    };
    /** Questions that only make sense with an extension. */
    const extended = {
        MAX_TEXTURE_MAX_ANISOTROPY_EXT: ["EXT_texture_filter_anisotropic", 0x84ff, fraction],
        VERTEX_ARRAY_BINDING_OES: ["OES_vertex_array_object", 0x85b5, thing(vertices)],
        FRAGMENT_SHADER_DERIVATIVE_HINT_OES: ["OES_standard_derivatives", 0x8b8b, whole],
        MAX_COLOR_ATTACHMENTS_WEBGL: ["WEBGL_draw_buffers", 0x8cdf, whole],
        MAX_DRAW_BUFFERS_WEBGL: ["WEBGL_draw_buffers", 0x8824, whole],
        ...Object.fromEntries(Array.from({ length: 16 }, (_, at) => [
            `DRAW_BUFFER${at}_WEBGL`, ["WEBGL_draw_buffers", 0x8825 + at, (gl, what) => colorOf(gl, what, false)],
        ])),
    };
    const extendedBy = new Map(Object.values(extended).map(([extension, what, answer]) => [what, { extension, answer }]));

    // --- Pictures ---
    /** The kinds of lists in which pages can hand over each kind of number. */
    const listsFor = new Map([
        [is.UNSIGNED_BYTE, [Uint8Array, Uint8ClampedArray]], [is.BYTE, [Int8Array]], [is.SHORT, [Int16Array]], [is.INT, [Int32Array]],
        [is.UNSIGNED_INT, [Uint32Array]], [is.FLOAT, [Float32Array]], [is.HALF_FLOAT, [Uint16Array]], [0x8d61, [Uint16Array]],
        ...["UNSIGNED_SHORT", "UNSIGNED_SHORT_5_6_5", "UNSIGNED_SHORT_4_4_4_4", "UNSIGNED_SHORT_5_5_5_1"].map((name) => [is[name], [Uint16Array]]),
        ...["UNSIGNED_INT_2_10_10_10_REV", "UNSIGNED_INT_10F_11F_11F_REV", "UNSIGNED_INT_5_9_9_9_REV", "UNSIGNED_INT_24_8"]
            .map((name) => [is[name], [Uint32Array]]),
    ]);
    /** Sends what a page hands over: bytes, a place in a buffer, or something that shows a picture. */
    const send = (gl, { target, level, internal, x = 0, y = 0, z = 0, size, border = 0, format, type, source, skip = 0, part, deep }) => {
        if (Number(border) !== 0) return fail(gl, is.INVALID_VALUE, undefined);
        if (!part && !own.get(gl).second && Number(internal) !== Number(format)) return fail(gl, is.INVALID_OPERATION, undefined);
        const [width = 0, height = 0, depth = 1] = size ?? [];
        if (source === null || source === undefined || typeof source === "number" || ArrayBuffer.isView(source)) {
            if (!size) throw new TypeError("This is no picture");
            if (ArrayBuffer.isView(source)) {
                const lists = listsFor.get(Number(type));
                if (lists && !lists.some((List) => source instanceof List)) return fail(gl, is.INVALID_OPERATION, undefined);
                if (skip) source = source.subarray(skip);
            }
            calls.sendPicture.call(gl, target, level, internal, x, y, z, width, height, depth, format, type, source, part, deep);
            return undefined;
        }
        let picture;
        let keeps = 0;
        let [across, down] = [Number(width), Number(height)];
        if (source instanceof ImageData) {
            picture = source.data;
            [across, down] = [source.width, source.height];
        } else {
            const found = drawable(source);
            if (!found) return fail(gl, is.INVALID_VALUE, undefined);
            picture = found.pixels;
            keeps = found.keeps ?? 0;
        }
        const may = calls.sendImage.call(gl, target, level, internal, x, y, z, format, type, picture, across, down, part, deep, keeps);
        if (!may) throw new DOMException("The picture is from another site", "SecurityError");
        return undefined;
    };

    // --- Uniforms ---
    /** How many numbers each type of uniform has, and what they are. */
    const uniformTypes = new Map();
    const uniformType = (names, count, kind, List) => names.split(" ").forEach((name) => uniformTypes.set(is[name], { count, kind, List }));
    ["FLOAT", "INT", "BOOL", "UNSIGNED_INT"].forEach((name, at) => {
        const [kind, List] = [[0, Float32Array], [1, Int32Array], [1, null], [2, Uint32Array]][at];
        uniformType(name, 1, kind, List);
        for (const count of [2, 3, 4]) uniformType(`${name}_VEC${count}`, count, kind, List);
    });
    for (const across of [2, 3, 4]) {
        for (const down of [2, 3, 4]) uniformType(`FLOAT_MAT${across === down ? across : `${across}x${down}`}`, across * down, 0, Float32Array);
    }
    uniformType(`SAMPLER_2D SAMPLER_CUBE SAMPLER_3D SAMPLER_2D_SHADOW SAMPLER_2D_ARRAY SAMPLER_2D_ARRAY_SHADOW SAMPLER_CUBE_SHADOW
        INT_SAMPLER_2D INT_SAMPLER_3D INT_SAMPLER_CUBE INT_SAMPLER_2D_ARRAY UNSIGNED_INT_SAMPLER_2D UNSIGNED_INT_SAMPLER_3D
        UNSIGNED_INT_SAMPLER_CUBE UNSIGNED_INT_SAMPLER_2D_ARRAY`.replace(/\s+/g, " "), 1, 1, Int32Array);
    const plainName = (name) => name.replace(/\[\d+\]$/, "");

    // --- Functions that both versions have ---
    const inBoth = {
        get canvas() { return own.get(this)?.canvas; },
        get drawingBufferWidth() { return calls.size.call(this)[0]; },
        get drawingBufferHeight() { return calls.size.call(this)[1]; },
        getContextAttributes() { return { ...own.get(this).attributes }; },
        isContextLost() { return false; },
        getSupportedExtensions() { return [...own.get(this).available]; },
        getExtension(name) {
            const { available, opened, second: isSecond } = own.get(this);
            const found = available.find((one) => one.toLowerCase() === String(name).toLowerCase());
            if (!found) return null;
            if (!opened.has(found)) opened.set(found, (isSecond ? laterExtensions : extensions)[found][1](this));
            return opened.get(found);
        },
        getParameter(what) {
            const { second: isSecond, opened } = own.get(this);
            what = Number(what);
            const more = extendedBy.get(what);
            if (more && opened.has(more.extension)) return more.answer(this, what);
            const answer = questions.get(what);
            if (!answer || (!isSecond && onlySecond.has(what))) return fail(this, is.INVALID_ENUM);
            return answer(this, what);
        },
        pixelStorei(what, value) {
            const mine = own.get(this);
            if (what === is.UNPACK_FLIP_Y_WEBGL) mine.flips = Boolean(value);
            else if (what === is.UNPACK_PREMULTIPLY_ALPHA_WEBGL) mine.multiplies = Boolean(value);
            else if (what === is.UNPACK_COLORSPACE_CONVERSION_WEBGL) mine.converts = Number(value);
            else if (!mine.second && what !== is.PACK_ALIGNMENT && what !== is.UNPACK_ALIGNMENT) return fail(this, is.INVALID_ENUM, undefined);
            return calls.pixelStorei.call(this, what, value);
        },
        async makeXRCompatible() { throw new DOMException("There are no headsets here", "InvalidStateError"); },
        // --- Shaders and programs ---
        createShader(type) {
            const shader = calls.createShader.call(this, type);
            if (shader) shaders.set(shader, { type: Number(type), source: "" });
            return shader;
        },
        shaderSource(shader, source) {
            source = String(source);
            calls.setSource.call(this, shader, source);
            if (shaders.has(shader)) shaders.get(shader).source = source;
        },
        getShaderSource(shader) { return shaders.get(shader)?.source ?? null; },
        getShaderParameter(shader, what) {
            if (what === is.DELETE_STATUS) return !calls.isShader.call(this, shader);
            const works = calls.shaderWorks.call(this, shader);
            if (works === null) return null;
            if (what === is.COMPILE_STATUS) return works;
            return what === is.SHADER_TYPE ? shaders.get(shader).type : fail(this, is.INVALID_ENUM);
        },
        attachShader(made, shader) {
            calls.pairShader.call(this, made, shader, true);
            if (!programs.has(made)) programs.set(made, new Set());
            programs.get(made).add(shader);
        },
        detachShader(made, shader) {
            calls.pairShader.call(this, made, shader, false);
            programs.get(made)?.delete(shader);
        },
        getAttachedShaders(made) { return calls.isProgram.call(this, made) ? [...programs.get(made) ?? []] : null; },
        getProgramParameter(made, what) {
            if (what === is.DELETE_STATUS) return !calls.isProgram.call(this, made);
            const answer = calls.programNumber.call(this, made, what);
            return what === is.LINK_STATUS || what === is.VALIDATE_STATUS ? answer !== null && Boolean(answer) : answer;
        },
        getActiveAttrib(made, at) {
            const found = calls.activeAttribute.call(this, made, at);
            return found ? activeInfo(found) : fail(this, is.INVALID_VALUE);
        },
        getActiveUniform(made, at) {
            const found = calls.activeUniform.call(this, made, at);
            return found ? activeInfo(found) : fail(this, is.INVALID_VALUE);
        },
        getUniformLocation(made, name) {
            const place = calls.getUniformLocation.call(this, made, name);
            if (place) places.set(place, String(name));
            return place;
        },
        getUniform(made, place) {
            const name = places.get(place);
            if (name === undefined) throw new TypeError("This is no place of a uniform");
            const count = calls.programNumber.call(this, made, is.ACTIVE_UNIFORMS);
            for (let at = 0; at < count; at++) {
                const [, type, its] = calls.activeUniform.call(this, made, at);
                if (plainName(its) !== plainName(name)) continue;
                const { count: many, kind, List } = uniformTypes.get(type);
                const values = calls.uniformNumbers.call(this, made, place, many, kind);
                if (!values) return null;
                if (many === 1) return List ? values[0] : Boolean(values[0]);
                return List ? new List(values) : values.map(Boolean);
            }
            return fail(this, is.INVALID_OPERATION);
        },
        getShaderPrecisionFormat(shader, kind) {
            const found = calls.precision.call(this, shader, kind);
            return found && precisionFormat(found);
        },
        // --- Vertices ---
        getVertexAttrib(at, what) {
            const isSecond = own.get(this).second;
            const divides = isSecond || own.get(this).opened.has("ANGLE_instanced_arrays");
            const allowed = [
                is.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING, is.VERTEX_ATTRIB_ARRAY_ENABLED, is.VERTEX_ATTRIB_ARRAY_SIZE,
                is.VERTEX_ATTRIB_ARRAY_STRIDE, is.VERTEX_ATTRIB_ARRAY_TYPE, is.VERTEX_ATTRIB_ARRAY_NORMALIZED, is.CURRENT_VERTEX_ATTRIB,
                isSecond && is.VERTEX_ATTRIB_ARRAY_INTEGER, divides && is.VERTEX_ATTRIB_ARRAY_DIVISOR,
            ];
            if (!allowed.includes(what)) return fail(this, is.INVALID_ENUM);
            const values = calls.vertexNumbers.call(this, at, what);
            if (!values) return null;
            switch (what) {
                case is.CURRENT_VERTEX_ATTRIB: return new Float32Array(values);
                case is.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING: return calls.thing.call(this, buffer, values[0]);
                case is.VERTEX_ATTRIB_ARRAY_ENABLED: case is.VERTEX_ATTRIB_ARRAY_NORMALIZED: case is.VERTEX_ATTRIB_ARRAY_INTEGER:
                    return values[0] !== 0;
                default: return values[0];
            }
        },
        vertexAttrib1fv(at, [x]) { calls.vertexAttrib1f.call(this, at, x); },
        vertexAttrib2fv(at, [x, y]) { calls.vertexAttrib2f.call(this, at, x, y); },
        vertexAttrib3fv(at, [x, y, z]) { calls.vertexAttrib3f.call(this, at, x, y, z); },
        vertexAttrib4fv(at, [x, y, z, w]) { calls.vertexAttrib4f.call(this, at, x, y, z, w); },
        // --- Buffers, textures and framebuffers ---
        getBufferParameter(target, what) {
            return what === is.BUFFER_SIZE || what === is.BUFFER_USAGE ? calls.bufferNumber.call(this, target, what) : fail(this, is.INVALID_ENUM);
        },
        getRenderbufferParameter(target, what) {
            const answer = calls.renderNumber.call(this, target, what);
            const hides = what === is.RENDERBUFFER_INTERNAL_FORMAT && answer === is.DEPTH24_STENCIL8 && !own.get(this).second;
            return hides ? is.DEPTH_STENCIL : answer;
        },
        getTexParameter(target, what) {
            const isFraction = [is.TEXTURE_MIN_LOD, is.TEXTURE_MAX_LOD, 0x84fe].includes(what);
            const answer = calls.texNumber.call(this, target, what, isFraction);
            return what === is.TEXTURE_IMMUTABLE_FORMAT && answer !== null ? Boolean(answer) : answer;
        },
        getFramebufferAttachmentParameter(target, part, what) {
            const canvas = onCanvas(this, target === is.READ_FRAMEBUFFER);
            const { second: isSecond, wishes } = own.get(this);
            if (canvas) {
                const parts = { [is.BACK]: is.COLOR_ATTACHMENT0, [is.DEPTH]: wishes.depth && is.DEPTH_ATTACHMENT, [is.STENCIL]: wishes.stencil && is.STENCIL_ATTACHMENT };
                if (!isSecond) return fail(this, is.INVALID_OPERATION);
                if (!(part in parts)) return fail(this, is.INVALID_ENUM);
                if (what === is.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE) return parts[part] ? is.FRAMEBUFFER_DEFAULT : is.NONE;
                if (what === is.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME) return fail(this, is.INVALID_ENUM);
                if (what === is.FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE && !wishes.alpha) return 0;
                part = parts[part];
                if (!part) return fail(this, is.INVALID_OPERATION);
            }
            const answer = calls.frameNumber.call(this, target, part, what);
            if (what !== is.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME || answer === null) return answer;
            const type = calls.frameNumber.call(this, target, part, is.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);
            return calls.thing.call(this, type === is.TEXTURE ? texture : render, answer);
        },
        stencilMask(mask) { calls.stencilMaskSeparate.call(this, is.FRONT_AND_BACK, mask); },
        texImage2D(target, level, internal, ...given) {
            if (given.length < 3) throw new TypeError("texImage2D takes 6 or 9 arguments");
            if (given.length < 6) {
                const [format, type, source] = given;
                return send(this, { target, level, internal, format, type, source });
            }
            const [width, height, border, format, type, source, skip] = given;
            return send(this, { target, level, internal, size: [width, height], border, format, type, source, skip });
        },
        texSubImage2D(target, level, x, y, ...given) {
            if (given.length < 3) throw new TypeError("texSubImage2D takes 7 or 9 arguments");
            if (given.length < 5) {
                const [format, type, source] = given;
                return send(this, { target, level, x, y, format, type, source, part: true });
            }
            const [width, height, format, type, source, skip] = given;
            return send(this, { target, level, x, y, size: [width, height], format, type, source, skip, part: true });
        },
        // Crust offers no compressed formats, so none of them is right.
        compressedTexImage2D() { fail(this, is.INVALID_ENUM); },
        compressedTexSubImage2D() { fail(this, is.INVALID_ENUM); },
        readPixels(x, y, width, height, format, type, to, skip = 0) {
            if (typeof to === "number") return calls.readInto.call(this, x, y, width, height, format, type, to);
            if (!ArrayBuffer.isView(to)) return fail(this, is.INVALID_VALUE, undefined);
            const lists = listsFor.get(Number(type));
            if (!lists) return fail(this, is.INVALID_ENUM, undefined);
            if (!lists.some((List) => to instanceof List)) return fail(this, is.INVALID_OPERATION, undefined);
            const start = skip * to.BYTES_PER_ELEMENT;
            calls.read.call(this, x, y, width, height, format, type, to.buffer, to.byteOffset + start, Math.max(0, to.byteLength - start));
            return undefined;
        },
    };

    // --- Functions of WebGL 2 ---
    const depthParts = { [is.COLOR]: is.COLOR_ATTACHMENT0, [is.DEPTH]: is.DEPTH_ATTACHMENT, [is.STENCIL]: is.STENCIL_ATTACHMENT };
    const forget = (gl, target, parts, ...area) => {
        const list = Array.from(parts, Number);
        calls.invalidate.call(gl, target, onCanvas(gl, target === is.READ_FRAMEBUFFER) ? list.map((part) => depthParts[part] ?? part) : list, ...area);
    };
    const inSecond = {
        drawBuffers,
        readBuffer(part) {
            const canvas = onCanvas(this, true);
            if (canvas ? part !== is.BACK && part !== is.NONE : part === is.BACK) return fail(this, is.INVALID_OPERATION, undefined);
            return calls.readBufferOf.call(this, part === is.BACK ? is.COLOR_ATTACHMENT0 : part);
        },
        drawRangeElements(mode, start, end, count, type, offset) {
            if (end < start) return fail(this, is.INVALID_VALUE, undefined);
            return calls.drawElements.call(this, mode, count, type, offset);
        },
        vertexAttribI4iv(at, values) { calls.vertexAttribI4i.call(this, at, ...values); },
        vertexAttribI4uiv(at, values) { calls.vertexAttribI4ui.call(this, at, ...values); },
        getBufferSubData(target, start, to, skip = 0, count = 0) {
            const room = to.length - skip;
            if (room < 0 || count > room) return fail(this, is.INVALID_VALUE, undefined);
            const one = to.BYTES_PER_ELEMENT ?? 1;
            const found = calls.bufferBytes.call(this, target, start, (count || room) * one);
            if (found) new Uint8Array(to.buffer, to.byteOffset + skip * one).set(new Uint8Array(found));
            return undefined;
        },
        texImage3D(target, level, internal, width, height, depth, border, format, type, source, skip) {
            return send(this, { target, level, internal, size: [width, height, depth], border, format, type, source, skip, deep: true });
        },
        texSubImage3D(target, level, x, y, z, width, height, depth, format, type, source, skip) {
            return send(this, { target, level, x, y, z, size: [width, height, depth], format, type, source, skip, part: true, deep: true });
        },
        compressedTexImage3D() { fail(this, is.INVALID_ENUM); },
        compressedTexSubImage3D() { fail(this, is.INVALID_ENUM); },
        invalidateFramebuffer(target, parts) { forget(this, target, parts); },
        invalidateSubFramebuffer(target, parts, x, y, width, height) { forget(this, target, parts, x, y, width, height); },
        getInternalformatParameter(target, format, what) {
            const found = calls.formatNumbers.call(this, target, format, what);
            return found && new Int32Array(found);
        },
        getSamplerParameter(made, what) {
            return calls.samplerNumber.call(this, made, what, what === is.TEXTURE_MIN_LOD || what === is.TEXTURE_MAX_LOD);
        },
        getIndexedParameter(what, at) {
            const found = calls.indexed.call(this, what, at);
            const isThing = what === is.UNIFORM_BUFFER_BINDING || what === is.TRANSFORM_FEEDBACK_BUFFER_BINDING;
            return isThing && found !== null ? calls.thing.call(this, buffer, found) : found;
        },
        getUniformIndices(made, names) { return calls.uniformIndices.call(this, made, names); },
        getActiveUniforms(made, indices, what) {
            const found = calls.uniformsNumbers.call(this, made, indices, what);
            return found && what === is.UNIFORM_IS_ROW_MAJOR ? found.map(Boolean) : found;
        },
        getActiveUniformBlockParameter(made, at, what) {
            const found = calls.blockNumbers.call(this, made, at, what);
            if (found === null) return null;
            if (what === is.UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES) return new Uint32Array(found);
            const refers = what === is.UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER || what === is.UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER;
            return refers ? Boolean(found) : found;
        },
        getTransformFeedbackVarying(made, at) {
            const found = calls.feedbackVarying.call(this, made, at);
            return found ? activeInfo(found) : fail(this, is.INVALID_VALUE);
        },
        // --- Queries ---
        beginQuery(target, query) {
            calls.beginQuery.call(this, target, query);
            own.get(this).asking.set(Number(target), query);
        },
        endQuery(target) {
            calls.endQuery.call(this, target);
            const { asking } = own.get(this);
            const query = asking.get(Number(target));
            asking.delete(Number(target));
            if (!query) return;
            young.add(query);
            later(() => young.delete(query));
        },
        getQuery(target, what) { return what === is.CURRENT_QUERY ? own.get(this).asking.get(Number(target)) ?? null : fail(this, is.INVALID_ENUM); },
        getQueryParameter(query, what) {
            const answer = calls.queryNumber.call(this, query, what);
            // Pages must not see an answer before their script gave others a turn.
            if (what === is.QUERY_RESULT_AVAILABLE && young.has(query)) return answer === null ? null : false;
            return what === is.QUERY_RESULT_AVAILABLE && answer !== null ? Boolean(answer) : answer;
        },
        // --- Waiting for the graphics card ---
        // The driver finishes everything when a page really waits, or asks after it did something else.
        fenceSync(condition, flags) {
            if (condition !== is.SYNC_GPU_COMMANDS_COMPLETE) return fail(this, is.INVALID_ENUM);
            if (flags) return fail(this, is.INVALID_VALUE);
            const sync = newSync([]);
            const state = { gl: this, done: false, old: false };
            syncs.set(sync, state);
            calls.flush.call(this);
            later(() => { state.old = true; });
            return sync;
        },
        isSync(sync) { return syncs.get(sync)?.gl === this; },
        deleteSync(sync) { if (sync) syncs.delete(sync); },
        clientWaitSync(sync) {
            const state = syncs.get(sync);
            if (state?.gl !== this) return fail(this, is.INVALID_OPERATION, is.WAIT_FAILED);
            if (state.done) return is.ALREADY_SIGNALED;
            if (!state.old) return is.TIMEOUT_EXPIRED;
            calls.finish.call(this);
            state.done = true;
            return is.CONDITION_SATISFIED;
        },
        waitSync(sync) { if (syncs.get(sync)?.gl !== this) fail(this, is.INVALID_OPERATION); },
        getSyncParameter(sync, what) {
            const state = syncs.get(sync);
            if (state?.gl !== this) return fail(this, is.INVALID_OPERATION);
            switch (what) {
                case is.OBJECT_TYPE: return is.SYNC_FENCE;
                case is.SYNC_CONDITION: return is.SYNC_GPU_COMMANDS_COMPLETE;
                case is.SYNC_FLAGS: return 0;
                case is.SYNC_STATUS:
                    if (state.old && !state.done) {
                        calls.finish.call(this);
                        state.done = true;
                    }
                    return state.done ? is.SIGNALED : is.UNSIGNALED;
                default: return fail(this, is.INVALID_ENUM);
            }
        },
    };

    // --- The two kinds of contexts ---
    /** Functions from Rust that only the ones above use. */
    const inner = new Set([
        "createNothing", "fail", "thing", "bufferNumber", "renderNumber", "frameNumber", "vertexNumbers", "samplerNumber",
        "uniformNumbers", "bufferBytes", "invalidate", "formatNumbers", "precision", "indexed", "blockNumbers", "uniformIndices",
        "uniformsNumbers", "feedbackVarying", "queryNumber", "numbers", "has", "bound", "size", "resize", "read", "readInto",
        "sendPicture", "sendImage", "setSource", "shaderWorks", "pairShader", "programNumber", "activeAttribute",
        "activeUniform", "texNumber", "drawInto", "readBufferOf", "make", "script",
    ]);
    const onlyInSecond = new RegExp(`^(${[
        ".*(Query|Sampler|TransformFeedback|VertexArray|Instanced)", "transformFeedbackVaryings", "bindBuffer(Base|Range)", "blitFramebuffer",
        "copyBufferSubData", "copyTexSubImage3D", "framebufferTextureLayer", "getActiveUniformBlockName", "getFragDataLocation",
        "getUniformBlockIndex", "uniformBlockBinding", "renderbufferStorageMultisample", "samplerParameter[fi]", "texStorage[23]D",
        "uniform[1-4]uiv?", "uniformMatrix[2-4]x[2-4]fv", "vertexAttribDivisor", "vertexAttribI.*", "clearBuffer.*",
    ].join("|")})$`);
    const contextKind = (name, constants, ...parts) => {
        const made = interfaces[name] = named(name, class { constructor() { refuse(); } });
        for (const [key, value] of Object.entries(constants)) {
            Object.defineProperty(made, key, { value, enumerable: true });
            Object.defineProperty(made.prototype, key, { value, enumerable: true });
        }
        for (const [key, value] of Object.entries(calls)) {
            if (inner.has(key) || (parts.length < 2 && onlyInSecond.test(key))) continue;
            Object.defineProperty(made.prototype, key, { value, writable: true, configurable: true, enumerable: true });
        }
        for (const part of parts) {
            for (const [key, member] of Object.entries(Object.getOwnPropertyDescriptors(part))) Object.defineProperty(made.prototype, key, member);
        }
        return made.prototype;
    };
    const firstProto = contextKind("WebGLRenderingContext", first, inBoth);
    const secondProto = contextKind("WebGL2RenderingContext", is, inBoth, inSecond);

    const open = (canvas, sheet, isSecond, width, height, options) => {
        const wish = (name, normal) => (options[name] === undefined ? normal : Boolean(options[name]));
        const attributes = {
            alpha: wish("alpha", true), antialias: wish("antialias", true), depth: wish("depth", true), desynchronized: false,
            failIfMajorPerformanceCaveat: wish("failIfMajorPerformanceCaveat", false), powerPreference: String(options.powerPreference ?? "default"),
            premultipliedAlpha: wish("premultipliedAlpha", true), preserveDrawingBuffer: wish("preserveDrawingBuffer", false),
            stencil: wish("stencil", false), xrCompatible: false,
        };
        const { alpha, depth, stencil, antialias, premultipliedAlpha, preserveDrawingBuffer } = attributes;
        const context = calls.make(
            isSecond ? secondProto : firstProto, kinds, sheet, isSecond, width, height, alpha, depth, stencil, antialias, premultipliedAlpha,
            preserveDrawingBuffer,
        );
        if (!context) return null;
        const offered = Object.entries(isSecond ? laterExtensions : extensions);
        own.set(context, {
            canvas, attributes, second: isSecond, wishes: { alpha, depth, stencil }, flips: false, multiplies: false,
            converts: is.BROWSER_DEFAULT_WEBGL, opened: new Map(), asking: new Map(),
            available: offered.filter(([, [needs]]) => !needs || needs.split(" ").some((name) => calls.has.call(context, name))).map(([name]) => name),
        });
        owners.set(context, { canvas, settings: attributes, sheet });
        calls.viewport.call(context, 0, 0, width, height);
        calls.scissor.call(context, 0, 0, width, height);
        return { context, resize: (across, down) => calls.resize.call(context, across, down) };
    };
    return { interfaces, open };
}
