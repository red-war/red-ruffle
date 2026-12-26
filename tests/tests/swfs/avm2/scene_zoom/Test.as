package {
    import flash.display.MovieClip;
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.display.StageScaleMode;
    import flash.events.Event;
    import flash.events.MouseEvent;
    import flash.text.TextField;

    // A game with a map that can be dragged. It follows the mouse step by step, and stops where its edges would come into view. The cities on
    // it react to clicks, and the first one has a menu that is only there as long as the mouse is on it. In front of it, there's a bar with a button that shows the first city, and one for another map.
    public class Test extends Sprite {
        private static const WIDTH:int = 1200;
        private static const HEIGHT:int = 900;

        private var layer:Sprite;
        private var ground:MovieClip;
        private var clicks:TextField = new TextField();
        private var targetX:int;
        private var targetY:int;
        private var dragX:int;
        private var dragY:int;
        private var isDragging:Boolean;
        private var menu:Sprite;

        public function Test() {
            stage.scaleMode = StageScaleMode.NO_SCALE;
            open(null);
            var controls:Sprite = new Sprite();
            controls.name = "controls";
            var bar:Sprite = new Sprite();
            bar.name = "bar";
            bar.addChild(rectangle(0, 0, 400, 20, 0x808080));
            bar.addChild(button("focus", 0, 0, focus));
            bar.addChild(button("next", 30, 0, open));
            controls.addChild(bar);
            clicks.name = "clicks";
            clicks.y = 280;
            clicks.mouseEnabled = false;
            controls.addChild(clicks);
            addChild(controls);
            addEventListener(Event.ENTER_FRAME, tick);
            stage.addEventListener(MouseEvent.MOUSE_UP, release);
        }

        private function open(event:Event):void {
            if (layer) removeChild(layer);
            layer = new Sprite();
            layer.name = "maps";
            ground = new MovieClip();
            ground.name = "ground";
            ground.addChild(rectangle(-WIDTH / 2, -HEIGHT / 2, WIDTH, HEIGHT, 0x406040));
            ground.addChild(button("city1", 40, 30, click));
            ground.addChild(button("city2", -590, -440, click));
            ground.addChild(new Sprite());
            ground.addEventListener(MouseEvent.MOUSE_DOWN, press);
            layer.addChild(ground);
            addChildAt(layer, 0);
            ground.x = targetX = 200;
            ground.y = targetY = 150;
        }

        private function focus(event:Event):void {
            targetX = 200 - 50;
            targetY = 150 - 40;
        }

        private function click(event:Event):void {
            clicks.appendText(event.target.name + " ");
            if (event.target.name != "city1" || menu) return;
            menu = new Sprite();
            menu.name = "menu";
            menu.addChild(rectangle(0, 0, 100, 30, 0xc0c0c0));
            menu.x = ground.mouseX - 20;
            menu.y = ground.mouseY - 15;
            Sprite(ground.getChildAt(ground.numChildren - 1)).addChild(menu);
        }

        private function watchMenu():void {
            if (menu && (menu.mouseX < 0 || menu.mouseX > menu.width || menu.mouseY < 0 || menu.mouseY > menu.height)) {
                menu.parent.removeChild(menu);
                menu = null;
            }
        }

        private function press(event:Event):void {
            dragX = stage.mouseX - ground.x;
            dragY = stage.mouseY - ground.y;
            isDragging = true;
        }

        private function release(event:Event):void {
            isDragging = false;
        }

        private function tick(event:Event):void {
            watchMenu();
            if (isDragging) {
                targetX = stage.mouseX - dragX;
                targetY = stage.mouseY - dragY;
            }
            targetX = Math.max(400 - WIDTH / 2, Math.min(targetX, WIDTH / 2));
            targetY = Math.max(300 - HEIGHT / 2, Math.min(targetY, HEIGHT / 2));
            ground.x = step(ground.x, targetX);
            ground.y = step(ground.y, targetY);
            ground.place = ground.x + "," + ground.y;
        }

        private static function step(place:int, target:int):int {
            return Math.abs(target - place) <= 2 ? target : place + int((target - place) / 2);
        }

        private static function button(name:String, x:int, y:int, onClick:Function):Sprite {
            var button:Sprite = new Sprite();
            button.name = name;
            button.x = x;
            button.y = y;
            button.addChild(rectangle(0, 0, 20, 20, 0xffffff));
            button.addEventListener(MouseEvent.CLICK, onClick);
            return button;
        }

        private static function rectangle(x:int, y:int, width:int, height:int, color:uint):Shape {
            var shape:Shape = new Shape();
            shape.graphics.beginFill(color);
            shape.graphics.drawRect(x, y, width, height);
            shape.graphics.endFill();
            return shape;
        }
    }
}
