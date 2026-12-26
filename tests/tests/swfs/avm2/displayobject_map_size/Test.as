package {
    import flash.display.Sprite;

    // The size of a map is that of its ground, even while something on it reaches beyond the edge.
    public class Test extends Sprite {
        public function Test() {
            var map:Sprite = new Sprite();
            addChild(map);
            var light:Sprite = part("light", 60, 10);
            map.addChild(part("ground", 100, 50));
            map.addChild(light);

            trace("// Without a ground that's known, everything counts");
            size(map);
            light.x = 80;
            size(map);
            light.rotation = 90;
            size(map);

            trace("// With it, nothing else does");
            map.getChildAt(0).name = "colorMaskPanel";
            size(map);
            light.rotation = 0;
            size(map);
            light.x = -30;
            light.y = 200;
            size(map);

            trace("// The map can still be made larger");
            map.scaleX = 2;
            map.scaleY = 3;
            size(map);

            trace("// Its parts and what it's in are as usual");
            size(light);
            size(this);
        }

        private function part(name:String, width:Number, height:Number):Sprite {
            var part:Sprite = new Sprite();
            part.name = name;
            part.graphics.beginFill(0xff0000);
            part.graphics.drawRect(0, 0, width, height);
            return part;
        }

        private function size(object:Sprite):void {
            trace(Math.round(object.width) + " x " + Math.round(object.height));
        }
    }
}
