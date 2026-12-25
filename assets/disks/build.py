"""Mako's disks in 3D, modelled and lit from nothing.

    python build.py <out.png> [side] [samples] [hard|external|optical|server]

It needs Blender as a Python module (`pip install bpy`). `pack.py` makes what the Finder reads.
"""
import math, os, sys
import bpy, bmesh
from mathutils import Vector

out = os.path.abspath(sys.argv[1]); side = int(sys.argv[2]) if len(sys.argv) > 2 else 512
spp = int(sys.argv[3]) if len(sys.argv) > 3 else 48
kind = sys.argv[4] if len(sys.argv) > 4 else "hard"
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
col = sc.collection

def mat(name, base, metal=0.0, rough=0.4, aniso=0.0, coat=0.0, emit=None, power=0.0, transmission=0.0, ior=1.45, tangent=False):
    m = bpy.data.materials.new(name); m.use_nodes = True
    t = m.node_tree; b = t.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*base, 1); b.inputs["Metallic"].default_value = metal
    b.inputs["Roughness"].default_value = rough; b.inputs["Anisotropic"].default_value = aniso
    b.inputs["Coat Weight"].default_value = coat; b.inputs["Coat Roughness"].default_value = 0.05
    b.inputs["Transmission Weight"].default_value = transmission; b.inputs["IOR"].default_value = ior
    if emit: b.inputs["Emission Color"].default_value = (*emit, 1); b.inputs["Emission Strength"].default_value = power
    if tangent:
        n = t.nodes.new("ShaderNodeTangent"); n.direction_type = "RADIAL"; n.axis = "Z"
        t.links.new(n.outputs[0], b.inputs["Tangent"])
    return m

def brushed(m, scale=(2.0, 260.0, 1.0), strength=0.035):
    t = m.node_tree; b = t.nodes["Principled BSDF"]
    co = t.nodes.new("ShaderNodeTexCoord"); mp = t.nodes.new("ShaderNodeMapping"); no = t.nodes.new("ShaderNodeTexNoise")
    mp.inputs["Scale"].default_value = scale; no.inputs["Scale"].default_value = 3.0; no.inputs["Detail"].default_value = 3.0
    bu = t.nodes.new("ShaderNodeBump"); bu.inputs["Strength"].default_value = strength; bu.inputs["Distance"].default_value = 0.02
    t.links.new(co.outputs["Object"], mp.inputs[0]); t.links.new(mp.outputs[0], no.inputs[0])
    t.links.new(no.outputs[0], bu.inputs["Height"]); t.links.new(bu.outputs[0], b.inputs["Normal"])
    return m

def outline(w, d, r, steps=14):
    """A rectangle with round corners whose curve starts softly."""
    pts = []
    for cx, cy, a0 in ((w-r, d-r, 0), (-w+r, d-r, 90), (-w+r, -d+r, 180), (w-r, -d+r, 270)):
        for i in range(steps+1):
            a = math.radians(a0 + 90*i/steps); n = 2.5
            c, s = math.cos(a), math.sin(a)
            pts.append((cx + r*math.copysign(abs(c)**(2/n), c), cy + r*math.copysign(abs(s)**(2/n), s)))
    return pts

def slab(name, pts, z0, z1, m, bevel=0.03, seg=5):
    n = len(pts)
    v = [(x, y, z0) for x, y in pts] + [(x, y, z1) for x, y in pts]
    f = [tuple(range(n-1, -1, -1)), tuple(range(n, 2*n))] + [(i, (i+1) % n, n+(i+1) % n, n+i) for i in range(n)]
    me = bpy.data.meshes.new(name); me.from_pydata(v, [], f); me.validate()
    bm = bmesh.new(); bm.from_mesh(me); bmesh.ops.recalc_face_normals(bm, faces=bm.faces); bm.to_mesh(me); bm.free()
    o = bpy.data.objects.new(name, me); col.objects.link(o); me.materials.append(m)
    for p in me.polygons: p.use_smooth = abs(p.normal.z) < 0.5
    if bevel:
        b = o.modifiers.new("b", "BEVEL"); b.width = bevel; b.segments = seg; b.limit_method = "ANGLE"; b.angle_limit = math.radians(50); b.harden_normals = True
    return o

def disc(name, x, y, r, z0, z1, m, bevel=0.0, n=160):
    return slab(name, [(x + r*math.cos(2*math.pi*i/n), y + r*math.sin(2*math.pi*i/n)) for i in range(n)], z0, z1, m, bevel, 4)

def ring(name, x, y, r, thick, z, m):
    bpy.ops.mesh.primitive_torus_add(location=(x, y, z), major_radius=r, minor_radius=thick, major_segments=192, minor_segments=24)
    o = bpy.context.object; o.name = name; o.data.materials.append(m)
    for p in o.data.polygons: p.use_smooth = True
    return o

def hole(o, x, y, r, z0, z1):
    c = disc("cut", x, y, r, z0, z1, dark); c.hide_render = True; c.display_type = "WIRE"
    b = o.modifiers.new("h", "BOOLEAN"); b.operation = "DIFFERENCE"; b.object = c; b.solver = "EXACT"

alu = brushed(mat("alu", (0.66, 0.675, 0.70), 1.0, 0.33))
side_m = mat("side", (0.70, 0.715, 0.745), 1.0, 0.24)
dark = mat("dark", (0.012, 0.013, 0.016), 0.0, 0.45)
base_m = mat("base", (0.075, 0.08, 0.09), 0.6, 0.38, coat=0.25)
chrome = mat("chrome", (0.93, 0.94, 0.96), 1.0, 0.07)
plat = mat("plat", (0.23, 0.265, 0.345), 1.0, 0.23, aniso=0.97, tangent=True)
arm_m = mat("arm", (0.87, 0.88, 0.90), 0.85, 0.38)
glass = mat("glass", (1, 1, 1), 0.0, 0.0, transmission=1.0, ior=1.12)
led = mat("led", (0.02, 0.2, 0.16), 0.0, 0.3, emit=(0.0, 0.62, 0.22), power=1.5)

W, D, H = 1.0, 0.80, 0.45
def front(name, x, z, w, h, m, r, out_=0.004, at=None):
    pts = outline(w, h, r, 8); n = len(pts); y = -(D if at is None else at)
    ve = [(x+a, y+0.01, z+b) for a, b in pts] + [(x+a, y-out_, z+b) for a, b in pts]
    f = [tuple(range(n)), tuple(range(2*n-1, n-1, -1))] + [(i, n+i, n+(i+1) % n, (i+1) % n) for i in range(n)]
    me = bpy.data.meshes.new(name); me.from_pydata(ve, [], f); o = bpy.data.objects.new(name, me); col.objects.link(o); me.materials.append(m)

def hard():
    global W, D, H
    corner = 0.21
    X, Y, R = -0.115, 0.03, 0.60

    slab("base", outline(W-0.012, D-0.012, corner), 0.0, 0.125, base_m, 0.035)
    slab("gap", outline(W-0.035, D-0.035, corner), 0.11, 0.155, dark, 0)
    top = slab("body", outline(W, D, corner), 0.145, H, side_m, 0.052, 8)
    top.data.materials.append(alu)
    for p in top.data.polygons:
        if p.normal.z > 0.9: p.material_index = 1
    hole(top, X, Y, R, H-0.15, H+0.2)
    disc("well", X, Y, R+0.004, H-0.152, H-0.146, dark)
    ring("rim", X, Y, R-0.002, 0.021, H-0.001, chrome)
    ring("track", X, Y, R-0.075, 0.004, H-0.094, chrome)
    disc("platter", X, Y, R-0.055, H-0.115, H-0.095, plat, 0.005)
    disc("hub", X, Y, 0.150, H-0.095, H-0.062, chrome, 0.012)
    disc("hub2", X, Y, 0.098, H-0.063, H-0.052, arm_m, 0.006)
    for i in range(6):
        a = math.radians(60*i + 20); disc("p%d" % i, X+0.068*math.cos(a), Y+0.068*math.sin(a), 0.0125, H-0.053, H-0.0505, dark, 0, 24)

    # The arm, from a pivot at the front right to the middle of the platter.
    piv = Vector((X+0.375, Y-0.270, 0)); tip = Vector((X+0.215, Y+0.215, 0))
    d = (tip-piv); L = d.length; u = d.normalized(); v = Vector((-u.y, u.x, 0))
    pts = [piv - u*0.05 + v*0.062, piv - u*0.05 - v*0.062, piv + u*(L*0.62) - v*0.026, tip - v*0.013, tip + v*0.013, piv + u*(L*0.62) + v*0.026]
    slab("arm", [(p.x, p.y) for p in pts], H-0.074, H-0.054, arm_m, 0.006, 3)
    disc("pivot", piv.x, piv.y, 0.088, H-0.094, H-0.046, arm_m, 0.012)
    disc("pivot2", piv.x, piv.y, 0.034, H-0.047, H-0.040, dark, 0.004)
    disc("glass_disc", X, Y, R-0.012, H-0.022, H-0.012, glass, 0.0)

    # Screws at the corners, and what is on the front.
    for sx, sy in ((1, 1), (-1, 1), (1, -1), (-1, -1)):
        x, y = sx*(W-0.125), sy*(D-0.125)
        disc("screw0", x, y, 0.050, H-0.002, H+0.0006, dark, 0, 48)
        disc("screw", x, y, 0.044, H-0.004, H+0.004, chrome, 0.004, 48)
        disc("slot", x, y, 0.021, H+0.003, H+0.0052, dark, 0, 6)
    front("lamp", 0.70, 0.292, 0.052, 0.017, led, 0.0165)


def cable(pts, r, m):
    c = bpy.data.curves.new("cable_", "CURVE"); c.dimensions = "3D"; c.bevel_depth = r; c.bevel_resolution = 10; c.resolution_u = 32
    s = c.splines.new("BEZIER"); s.bezier_points.add(len(pts)-1)
    for p, co in zip(s.bezier_points, pts): p.co = co; p.handle_left_type = p.handle_right_type = "AUTO"
    o = bpy.data.objects.new("cable_", c); col.objects.link(o); c.materials.append(m); return o

def external():
    """A portable drive in Mako's blue, with its cable."""
    w, d, h = 0.80, 0.70, 0.27
    body = mat("blue", (0.045, 0.27, 0.62), 1.0, 0.30, coat=0.35)
    topm = brushed(mat("blue2", (0.022, 0.185, 0.50), 1.0, 0.40))
    ox, oy = -0.10, 0.10
    move = lambda pts: [(x+ox, y+oy) for x, y in pts]
    slab("base", move(outline(w-0.03, d-0.03, 0.20)), 0.0, 0.05, dark, 0.02)
    t = slab("body", move(outline(w, d, 0.215)), 0.018, h, body, 0.062, 9)
    t.data.materials.append(topm)
    for p in t.data.polygons:
        if p.normal.z > 0.9: p.material_index = 1
    # A line cut in the top, and a small plate.
    slab("line", move(outline(w-0.115, d-0.115, 0.125)), h-0.02, h+0.0012, body, 0)
    slab("plate", move(outline(w-0.127, d-0.127, 0.115)), h-0.02, h+0.0022, topm, 0)
    front("lamp", ox+0.52, 0.145, 0.046, 0.015, led, 0.0145, at=d-oy)
    rub = mat("rubber", (0.72, 0.735, 0.76), 0.0, 0.45, coat=0.2)
    cable([(ox+0.35, oy+d-0.02, 0.13), (0.62, 0.93, 0.12), (0.93, 0.55, 0.045), (0.90, 0.02, 0.045), (0.86, -0.42, 0.045)], 0.036, rub)
    slab("plug", [(0.86+x, -0.50+y) for x, y in outline(0.072, 0.12, 0.05)], 0.0, 0.105, rub, 0.025)
    slab("usb", [(0.86+x, -0.665+y) for x, y in outline(0.050, 0.075, 0.012)], 0.030, 0.078, chrome, 0.018)

def rainbow():
    m = bpy.data.materials.new("rainbow"); m.use_nodes = True; t = m.node_tree; b = t.nodes["Principled BSDF"]
    b.inputs["Metallic"].default_value = 1.0; b.inputs["Roughness"].default_value = 0.17; b.inputs["Anisotropic"].default_value = 0.9
    n = t.nodes.new("ShaderNodeTangent"); n.direction_type = "RADIAL"; n.axis = "Z"; t.links.new(n.outputs[0], b.inputs["Tangent"])
    co = t.nodes.new("ShaderNodeTexCoord"); g = t.nodes.new("ShaderNodeTexGradient"); g.gradient_type = "RADIAL"
    r = t.nodes.new("ShaderNodeValToRGB"); e = r.color_ramp.elements
    cs = [(0.74, 0.76, 0.80), (0.80, 0.80, 0.83), (0.55, 0.80, 0.95), (0.62, 0.58, 0.95), (0.95, 0.58, 0.78), (0.98, 0.80, 0.50), (0.66, 0.92, 0.66), (0.80, 0.81, 0.84), (0.72, 0.74, 0.78)]
    ps = [0.0, 0.07, 0.13, 0.17, 0.21, 0.25, 0.29, 0.36, 0.5]
    full = [(p, c) for p, c in zip(ps, cs)] + [(p+0.5, c) for p, c in zip(ps, cs) if p > 0]
    e[0].position = 0; e[0].color = (*full[0][1], 1); e[1].position = 1; e[1].color = (*full[-1][1], 1)
    for p, c in full[1:-1]: x = e.new(p); x.color = (*c, 1)
    t.links.new(co.outputs["Object"], g.inputs[0]); t.links.new(g.outputs[0], r.inputs[0]); t.links.new(r.outputs[0], b.inputs["Base Color"])
    return m

def tube(name, r0, r1, z0, z1, m, bevel=0.006, n=220):
    v = []; f = []
    for r, z in ((r0, z0), (r1, z0), (r1, z1), (r0, z1)):
        v += [(r*math.cos(2*math.pi*i/n), r*math.sin(2*math.pi*i/n), z) for i in range(n)]
    for k in range(4):
        a, b_ = k*n, ((k+1) % 4)*n
        f += [(a+i, a+(i+1) % n, b_+(i+1) % n, b_+i) for i in range(n)]
    me = bpy.data.meshes.new(name); me.from_pydata(v, [], f)
    bm = bmesh.new(); bm.from_mesh(me); bmesh.ops.recalc_face_normals(bm, faces=bm.faces); bm.to_mesh(me); bm.free()
    o = bpy.data.objects.new(name, me); col.objects.link(o); me.materials.append(m)
    for p in me.polygons: p.use_smooth = abs(p.normal.z) < 0.5
    x = o.modifiers.new("b", "BEVEL"); x.width = bevel; x.segments = 3; x.limit_method = "ANGLE"; x.harden_normals = True
    return o

def optical():
    clear = mat("clear", (0.80, 0.84, 0.90), 0.0, 0.06, transmission=0.55, ior=1.35, coat=0.6)
    z = 0.12
    tube("data", 0.385, 0.985, z, z+0.026, rainbow())
    tube("edge", 0.985, 1.0, z, z+0.026, clear, 0.006)
    tube("mirror", 0.345, 0.387, z, z+0.0265, chrome, 0.003)
    tube("middle", 0.135, 0.346, z, z+0.026, clear, 0.006)
    tube("ring_", 0.262, 0.274, z+0.02, z+0.033, clear, 0.004)

def server():
    """Two units of a rack, one over the other, and the light of the network."""
    grey = mat("graphite", (0.115, 0.122, 0.14), 0.9, 0.34, coat=0.25)
    topg = brushed(mat("graphite2", (0.085, 0.092, 0.108), 1.0, 0.42))
    bay = mat("bay", (0.50, 0.52, 0.56), 0.55, 0.42)
    blue = mat("blue_lamp", (0.0, 0.2, 0.5), 0.0, 0.3, emit=(0.02, 0.42, 1.0), power=2.2)
    w, d = 1.0, 0.72
    for k in range(2):
        z = 0.02 + k*0.335
        s = slab("u%d" % k, outline(w, d, 0.13), z, z+0.315, grey, 0.038, 7)
        s.data.materials.append(topg)
        for p in s.data.polygons:
            if p.normal.z > 0.9: p.material_index = 1
        for i in range(3):
            front("g%d%d" % (k, i), -0.66+i*0.36, z+0.158, 0.155, 0.075, bay, 0.022, 0.012, at=d)
            front("f%d%d" % (k, i), -0.66+i*0.36, z+0.118, 0.115, 0.007, dark, 0.0065, 0.0145, at=d)
        front("a%d" % k, 0.66, z+0.190, 0.024, 0.024, led, 0.0239, 0.006, at=d)
        front("b%d" % k, 0.76, z+0.190, 0.024, 0.024, blue, 0.0239, 0.006, at=d)
        for i in range(4): front("v%d%d" % (k, i), 0.71, z+0.128-i*0.020, 0.085, 0.0045, dark, 0.004, 0.003, at=d)

globals()[kind]()

# ---- light: big soft boxes, none of them seen
def area(loc, size, power, look=(0, 0, 0.2), color=(1, 1, 1), size_y=None):
    l = bpy.data.lights.new("a", "AREA"); l.energy = power; l.size = size; l.color = color
    if size_y: l.shape = "RECTANGLE"; l.size_y = size_y
    o = bpy.data.objects.new("a", l); col.objects.link(o); o.location = loc
    o.rotation_euler = (Vector(look)-Vector(loc)).to_track_quat("-Z", "Y").to_euler(); o.visible_camera = False
    return o
area((-0.6, 1.9, 3.1), 3.0, 62, size_y=1.0)
area((1.5, 0.6, 3.4), 0.5, 13, look=(-0.1, 0, 0.3), size_y=1.6)
area((-3.4, -1.0, 2.4), 1.6, 46, color=(0.93, 0.96, 1.0), size_y=3.0)
area((3.2, -1.4, 1.8), 1.0, 30, color=(1.0, 0.97, 0.93), size_y=2.6)
area((0.0, -4.0, 0.9), 3.2, 34, size_y=0.8)
w = bpy.data.worlds.new("w"); sc.world = w; w.use_nodes = True; t = w.node_tree
bg = t.nodes["Background"]; co = t.nodes.new("ShaderNodeTexCoord"); se = t.nodes.new("ShaderNodeSeparateXYZ"); ra = t.nodes.new("ShaderNodeValToRGB")
ra.color_ramp.elements[0].color = (0.10, 0.105, 0.12, 1); ra.color_ramp.elements[1].color = (0.95, 0.97, 1.0, 1)
ra.color_ramp.elements[0].position = 0.42; ra.color_ramp.elements[1].position = 0.95
ma = t.nodes.new("ShaderNodeMapRange"); ma.inputs[1].default_value = -1; ma.inputs[2].default_value = 1
t.links.new(co.outputs["Generated"], se.inputs[0]); t.links.new(se.outputs[2], ma.inputs[0]); t.links.new(ma.outputs[0], ra.inputs[0]); t.links.new(ra.outputs[0], bg.inputs[0])
bg.inputs[1].default_value = 0.62

cam = bpy.data.cameras.new("c"); cam.lens = 85; o = bpy.data.objects.new("c", cam); col.objects.link(o); sc.camera = o
el = math.radians(47); dist = 6.1; aim = Vector({"hard": (0, -0.02, 0.19), "external": (0, 0.02, 0.10), "optical": (0, 0, 0.12), "server": (0, -0.02, 0.26)}[kind])
o.location = aim + Vector((0, -math.cos(el)*dist, math.sin(el)*dist)); o.rotation_euler = (aim-o.location).to_track_quat("-Z", "Y").to_euler()

r = sc.render; r.engine = "CYCLES"; sc.cycles.device = "CPU"; sc.cycles.samples = spp; sc.cycles.use_denoising = True
sc.cycles.max_bounces = 10; r.threads_mode = "FIXED"; r.threads = 4
r.resolution_x = r.resolution_y = side; r.film_transparent = True; r.image_settings.file_format = "PNG"; r.image_settings.color_mode = "RGBA"; r.image_settings.color_depth = "16"
sc.view_settings.view_transform = "AgX"; sc.view_settings.look = "AgX - Medium High Contrast"; sc.view_settings.exposure = {"optical": 0.02}.get(kind, 0.30)
r.filepath = out; bpy.ops.render.render(write_still=True); print("made", out)
