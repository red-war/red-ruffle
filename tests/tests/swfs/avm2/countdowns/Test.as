package {
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.text.TextField;

    // Has something to wait for in two ways, and shows in which frames that was over.
    public class Test extends Sprite {
        private var state:TextField = new TextField();
        private var frame:int;

        public function Test() {
            state.name = "state";
            addChild(state);
            Round.begin();
            new Break().begin();
            // This is what's in use by now, but it's still the first one that listens
            new Break().begin();
            addEventListener(Event.ENTER_FRAME, onFrame);
        }

        private function onFrame(event:Event):void {
            frame++;
            if (frame == 20 || frame == 40) {
                Round.answers++;
            }
            Round.tick(frame);
            Break.frame = frame;
            state.text = [Round.end, Round.complaints, Break.end].join(" ");
        }
    }
}

import flash.events.TimerEvent;
import flash.utils.Timer;

class Texts {
    public static function find(key:String):String {
        return key + ": ";
    }
}

// Is over after 100 frames, unless there's no second answer by then.
class Round {
    public static var answers:int;
    public static var complaints:String = "";
    public static var end:int;
    private static var left:int;
    private static var isWaiting:Boolean;

    public static function begin():void {
        left = 100;
        isWaiting = true;
    }

    public static function tick(frame:int):void {
        if (isWaiting) {
            --left;
            if (left == 0) {
                if (answers >= 2) {
                    isWaiting = false;
                    end = frame;
                } else {
                    complaints += Texts.find("round_is_slow");
                    left = 15;
                }
            }
        }
    }
}

// Is over after 30 steps of a timer that all of them share.
class Break {
    public static var frame:int;
    public static var end:int;
    private static var timer:Timer;
    private var length:int = 30;
    private var text:String;

    public function begin():void {
        if (!timer) {
            timer = new Timer(100);
            timer.addEventListener(TimerEvent.TIMER, onTimer);
        }
        timer.reset();
        timer.start();
    }

    private function onTimer(event:TimerEvent):void {
        text = Texts.find("break_is_over_in") + (this.length - timer.currentCount);
        if (timer.currentCount >= this.length) {
            timer.stop();
            end = frame;
        }
    }
}
