port module Main exposing (main)

import Api exposing (Game, Status(..))
import Browser
import Browser.Events
import Browser.Navigation as Nav
import Chess
import Dict
import Html exposing (..)
import Html.Attributes as A exposing (class, classList)
import Html.Events as E
import Html.Keyed as Keyed
import Json.Decode as D
import Json.Encode as JE
import Process
import Svg
import Svg.Attributes as SA
import Task
import Time
import Url exposing (Url)
import Url.Parser as P exposing ((</>))



-- PORTS


port wsOpen : String -> Cmd msg


port wsClose : () -> Cmd msg


port wsSend : JE.Value -> Cmd msg


port wsMessage : (D.Value -> msg) -> Sub msg


port wsStatus : (Bool -> msg) -> Sub msg


port copyText : String -> Cmd msg


port shareLink : { title : String, url : String } -> Cmd msg


port sound : String -> Cmd msg


port checkVersion : () -> Cmd msg


{-| Remembers the piece set in this browser.
-}
port savePieces : String -> Cmd msg


{-| Remembers your preferences in this browser: `{ prefs, unsaved }`.
-}
port savePrefs : JE.Value -> Cmd msg


{-| A game against the computer on this device (no connection needed).
-}
port localNew : JE.Value -> Cmd msg


{-| The games kept on this device, as the home page lists them.
-}
port localGames : (D.Value -> msg) -> Sub msg


{-| The browser went on or offline (offline games are uploaded on return).
-}
port netStatus : (Bool -> msg) -> Sub msg


{-| Open the video call with this id (static/index.html hands it to Piper).
-}
port callOpen : String -> Cmd msg


{-| The call this page is in: `{ id, error }`, both nullable.
-}
port callChanged : (D.Value -> msg) -> Sub msg


{-| Who this page is, for the live socket (friends, who's online, invites).
-}
port liveAs : Int -> Cmd msg


port liveMessage : (D.Value -> msg) -> Sub msg


main : Program Flags Model Msg
main =
    Browser.application
        { init = init
        , update = update
        , view = view
        , subscriptions = subscriptions
        , onUrlRequest = LinkClicked
        , onUrlChange = UrlChanged
        }



-- MODEL


type alias Flags =
    { origin : String, pieces : String, online : Bool, prefs : Api.Prefs, prefsUnsaved : Bool, calls : Bool }


type Route
    = Home
    | Play String
    | Account
    | Leaderboard
    | FriendLink String
    | NotFound


route : Url -> Route
route url =
    P.parse
        (P.oneOf
            [ P.map Home P.top
            , P.map Play (P.s "g" </> P.string)
            , P.map Account (P.s "account")
            , P.map Leaderboard (P.s "leaderboard")
            , P.map FriendLink (P.s "f" </> P.string)
            ]
        )
        url
        |> Maybe.withDefault NotFound


type alias Model =
    { key : Nav.Key
    , origin : String
    , pieces : String
    , piecesOpen : Bool
    , route : Route
    , now : Int
    , me : Maybe Api.Me
    , loadError : Maybe String
    , nameDraft : String
    , editingName : Bool
    , clock : String
    , color : String
    , prefs : Api.Prefs

    -- Changed here, and the server doesn't have it yet.
    , prefsUnsaved : Bool
    , prefsSending : Bool
    , creating : Bool
    , creatingBot : Maybe Int
    , localGames : List Api.Summary
    , online : Bool

    -- Whether there are video calls here, and the one this page is in.
    , calls : Bool
    , call : Maybe String
    , play : Maybe PlayState
    , account : AccountForm
    , leaderboard : Maybe (Result String Api.Leaderboard)
    , toast : Maybe ( Int, String )
    , toastSeq : Int

    -- The toast that's your opponent calling, and their call: tap to join.
    , ringing : Maybe ( Int, String )

    -- Friends, over the live socket, for this player.
    , liveId : Maybe Int
    , live : Maybe Api.Live
    , friendCode : Maybe String
    , linkCopied : Bool
    , inviting : Maybe Int
    , removing : Maybe Int
    , search : String
    , found : Maybe ( String, List ( Int, String ) )

    -- The friend link this page opened: whose it is and how you stand.
    , friendLink : Maybe (Result String ( String, String ))
    , adding : Bool
    }


type alias AccountForm =
    { mode : AccountMode
    , name : String
    , password : String
    , busy : Bool
    , error : Maybe String
    , done : Maybe String
    }


type AccountMode
    = Claiming
    | SigningIn


type alias Drag =
    { from : Int
    , x : Float
    , y : Float
    , moved : Bool
    }


type alias PlayState =
    { id : String
    , game : Maybe Game
    , receivedAt : Int
    , connected : Bool
    , selected : Maybe Int
    , drag : Maybe Drag
    , promotion : Maybe ( Int, Int )
    , flip : Bool
    , viewing : Maybe Int
    , optimistic : Maybe String
    , sent : Maybe ( String, Bool )
    , animate : Bool
    , confirmResign : Bool
    , copied : Bool
    , overlayClosed : Bool
    , joinName : String
    , joining : Bool
    , chatDraft : String
    , typingUntil : Int
    , typingSentAt : Int
    , toast : Maybe ( Api.ChatMessage, Int )
    , hintLevel : Int
    , arrow : Maybe ( Int, String )
    , hintAsked : Maybe Int
    , coachHelp : Bool

    -- How many chat messages had come when the chat was last open.
    , chatSeen : Int
    }


newPlay : String -> String -> PlayState
newPlay id name =
    { id = id
    , game = Nothing
    , receivedAt = 0
    , connected = False
    , selected = Nothing
    , drag = Nothing
    , promotion = Nothing
    , flip = False
    , viewing = Nothing
    , optimistic = Nothing
    , sent = Nothing
    , animate = False
    , confirmResign = False
    , copied = False
    , overlayClosed = False
    , joinName = name
    , joining = False
    , chatDraft = ""
    , typingUntil = 0
    , typingSentAt = 0
    , toast = Nothing
    , hintLevel = 0
    , arrow = Nothing
    , hintAsked = Nothing
    , coachHelp = False
    , chatSeen = 0
    }


emptyAccount : AccountForm
emptyAccount =
    { mode = Claiming, name = "", password = "", busy = False, error = Nothing, done = Nothing }


init : Flags -> Url -> Nav.Key -> ( Model, Cmd Msg )
init flags url key =
    let
        model =
            { key = key
            , origin = flags.origin
            , pieces =
                if List.any (\s -> s.id == flags.pieces) pieceSets then
                    flags.pieces

                else
                    "classic"
            , piecesOpen = False
            , route = Home
            , now = 0
            , me = Nothing
            , loadError = Nothing
            , nameDraft = ""
            , editingName = False
            , clock = "none"
            , color = "random"
            , prefs = flags.prefs
            , prefsUnsaved = flags.prefsUnsaved
            , prefsSending = False
            , creating = False
            , creatingBot = Nothing
            , localGames = []
            , online = flags.online
            , calls = flags.calls
            , call = Nothing
            , play = Nothing
            , account = emptyAccount
            , leaderboard = Nothing
            , toast = Nothing
            , toastSeq = 0
            , ringing = Nothing
            , liveId = Nothing
            , live = Nothing
            , friendCode = Nothing
            , linkCopied = False
            , inviting = Nothing
            , removing = Nothing
            , search = ""
            , found = Nothing
            , friendLink = Nothing
            , adding = False
            }

        ( m, cmd ) =
            enter (route url) model
    in
    ( m, Cmd.batch [ cmd, Api.me GotMe, Task.perform Tick Time.now ] )


{-| Switching pages opens or closes the game socket.
-}
enter : Route -> Model -> ( Model, Cmd Msg )
enter r model =
    let
        closing =
            case ( model.play, r ) of
                ( Just p, Play id ) ->
                    p.id /= id

                ( Just _, _ ) ->
                    True

                _ ->
                    False

        name =
            model.me |> Maybe.map (.player >> .name) |> Maybe.withDefault ""
    in
    case r of
        Play id ->
            if Maybe.map .id model.play == Just id then
                ( { model | route = r }, Cmd.none )

            else
                ( { model | route = r, play = Just (newPlay id name) }
                , Cmd.batch [ wsOpen id ]
                )

        _ ->
            ( { model | route = r, play = Nothing, account = { emptyAccount | name = name }, friendLink = Nothing, adding = False, removing = Nothing }
            , Cmd.batch
                [ case r of
                    FriendLink code ->
                        Api.friendLink code GotFriendLink

                    Leaderboard ->
                        Api.leaderboard GotLeaderboard

                    Account ->
                        Api.leaderboard GotLeaderboard

                    _ ->
                        Cmd.none
                , if closing then
                    wsClose ()

                  else
                    Cmd.none
                , if closing then
                    Api.me GotMe

                  else
                    Cmd.none
                ]
            )



-- UPDATE


type alias Point =
    { x : Float, y : Float }


type Msg
    = LinkClicked Browser.UrlRequest
    | UrlChanged Url
    | Tick Time.Posix
    | GotMe (Result String Api.Me)
    | EditName
    | NameInput String
    | SaveName
    | NameSaved (Result String Api.Player)
    | PickClock String
    | PickColor String
    | Create
    | CreateBot Int
    | StartLocal Int Time.Posix
    | GotLocalGames D.Value
    | NetStatus Bool
    | ToggleCoach
    | ToggleCoachHelp
    | ToggleMoves
    | ToggleChat
    | PrefsSaved Api.Prefs (Result String ())
    | AskHint
    | TakeBack
    | ShowArrow Int String
    | Created (Result String String)
    | WsMessage D.Value
    | GotGame Game Time.Posix
    | WsStatus Bool
    | PointerDown Point
    | PointerMove Point
    | PointerUp Point
    | Promote Char
    | CancelPromotion
    | Send String
    | Resign
    | Flip
    | PickPieces String
    | TogglePieces
    | ViewPly (Maybe Int)
    | Step Int
    | KeyDown String
    | Copy
    | Share
    | Uncopy
    | CloseOverlay
    | JoinNameInput String
    | Join
    | JoinNameSaved (Result String Api.Player)
    | AccountMode AccountMode
    | AccountName String
    | PasswordInput String
    | SubmitAccount
    | AccountDone (Result String Api.Player)
    | SignOut
    | SignedOut (Result String Api.Player)
    | DismissToast Int
    | StartCall String
    | CallChanged D.Value
    | ChatInput String
    | SendChat
    | LiveMessage D.Value
    | GotLeaderboard (Result String Api.Leaderboard)
    | GotFriendCode (Result String String)
    | CopyFriendLink
    | UncopyFriendLink
    | ShareFriendLink
    | GotFriendLink (Result String ( String, String ))
    | AddByLink String
    | AddedByLink (Result String ())
    | AddFriend String
    | SearchInput String
    | SearchDue String
    | Found String (Result String (List ( Int, String )))
    | AskFriend String
    | AcceptFriend Int
    | RemoveFriend Int
    | KeepFriend
    | FriendDone (Result String ())
    | InviteFriend Int
    | InviteMade (Result String String)
    | AnswerInvite String Bool
    | InviteAnswered Bool (Result String String)


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        LinkClicked (Browser.Internal url) ->
            ( model, Nav.pushUrl model.key (Url.toString url) )

        LinkClicked (Browser.External href) ->
            ( model, Nav.load href )

        UrlChanged url ->
            enter (route url) model

        Tick t ->
            ( { model | now = Time.posixToMillis t }, Cmd.none )

        GotMe (Ok me) ->
            let
                play =
                    model.play
                        |> Maybe.map
                            (\p ->
                                if p.joinName == "" then
                                    { p | joinName = me.player.name }

                                else
                                    p
                            )
            in
            let
                a =
                    model.account
            in
            { model
                | me = Just me
                , loadError = Nothing
                , play = play
                , account =
                    if model.me == Nothing && a.name == "" then
                        { a | name = me.player.name }

                    else
                        a
            }
                |> goLive me.player.id
                |> andThen (syncPrefs me.player.prefs)

        GotMe (Err e) ->
            ( { model | loadError = Just e }, Cmd.none )

        EditName ->
            ( { model | editingName = True, nameDraft = myName model }, Cmd.none )

        NameInput s ->
            ( { model | nameDraft = oneWord s }, Cmd.none )

        SaveName ->
            if String.trim model.nameDraft == myName model then
                ( { model | editingName = False }, Cmd.none )

            else
                ( model, Api.setName model.nameDraft NameSaved )

        NameSaved (Ok p) ->
            ( setPlayer p { model | editingName = False }, Cmd.none )

        NameSaved (Err e) ->
            toast e model

        PickClock c ->
            ( { model | clock = c }, Cmd.none )

        PickColor c ->
            ( { model | color = c }, Cmd.none )

        Create ->
            ( { model | creating = True }, Api.createGame { clock = model.clock, color = model.color, level = Nothing, coach = False } Created )

        CreateBot level ->
            if offline model then
                ( { model | creating = True }, Task.perform (StartLocal level) Time.now )

            else
                ( { model | creating = True, creatingBot = Just level }, Api.createGame { clock = model.clock, color = model.color, level = Just level, coach = model.prefs.coach } Created )

        StartLocal level t ->
            let
                id =
                    "local-" ++ String.fromInt (Time.posixToMillis t)
            in
            ( { model | creating = False, creatingBot = Nothing }
            , Cmd.batch
                [ localNew
                    (JE.object
                        [ ( "id", JE.string id )
                        , ( "level", JE.int level )
                        , ( "color", JE.string model.color )
                        , ( "coach", JE.bool model.prefs.coach )
                        , ( "name", JE.string (myName model) )
                        ]
                    )
                , Nav.pushUrl model.key ("/g/" ++ id)
                ]
            )

        GotLocalGames v ->
            let
                games =
                    D.decodeValue (D.list Api.summaryDecoder) v |> Result.withDefault model.localGames
            in
            -- Fewer here means some were uploaded: they're in "Your games" now.
            ( { model | localGames = games }
            , if List.length games < List.length model.localGames then
                Api.me GotMe

              else
                Cmd.none
            )

        NetStatus up ->
            ( { model | online = up }
            , if up && not model.online then
                Api.me GotMe

              else
                Cmd.none
            )

        ToggleCoach ->
            changePrefs (\p -> { p | coach = not p.coach }) model

        ToggleCoachHelp ->
            changePrefs (\p -> { p | coachHelp = not p.coachHelp }) model

        ToggleMoves ->
            changePrefs (\p -> { p | moves = not p.moves }) model

        ToggleChat ->
            changePrefs (\p -> { p | chat = not p.chat }) (mapPlay seenChat model)

        PrefsSaved sent result ->
            let
                m =
                    { model | prefsSending = False }
            in
            if result /= Ok () then
                -- Still unsaved: goes up with the next `me`.
                ( m, Cmd.none )

            else if sent == m.prefs then
                keepPrefs { m | prefsUnsaved = False }

            else
                sendPrefs m

        AskHint ->
            withPlay model
                (\p g ->
                    let
                        fresh =
                            g.hint |> Maybe.map (\h -> h.ply == List.length g.moves) |> Maybe.withDefault False
                    in
                    ( { p | hintLevel = min 2 (p.hintLevel + 1), viewing = Nothing, arrow = Nothing }
                    , if fresh then
                        Cmd.none

                      else
                        action "hint"
                    )
                )

        TakeBack ->
            ( mapPlay (\p -> { p | hintLevel = 0, arrow = Nothing, selected = Nothing }) model, action "takeBack" )

        ShowArrow ply uci ->
            ( mapPlay (\p -> { p | viewing = normalizeView p (Just ply), arrow = Just ( ply, uci ), selected = Nothing, animate = False }) model, Cmd.none )

        Created (Ok id) ->
            ( { model | creating = False, creatingBot = Nothing }, Nav.pushUrl model.key ("/g/" ++ id) )

        Created (Err e) ->
            case model.creatingBot of
                -- No connection: play the computer on this device instead.
                Just level ->
                    if Api.isOffline e then
                        ( model, Task.perform (StartLocal level) Time.now )

                    else
                        toast e { model | creating = False, creatingBot = Nothing }

                Nothing ->
                    toast e { model | creating = False }

        WsMessage v ->
            case D.decodeValue Api.serverMsgDecoder v of
                Ok (Api.State g) ->
                    ( model, Task.perform (GotGame g) Time.now )

                Ok (Api.Typing _) ->
                    ( mapPlay (\p -> { p | typingUntil = model.now + 3500 }) model, Task.perform Tick Time.now )

                Ok (Api.Problem p) ->
                    let
                        cleared =
                            mapPlay (\s -> { s | optimistic = Nothing, sent = Nothing, joining = False }) model
                    in
                    toast p cleared

                Err _ ->
                    ( model, checkVersion () )

        GotGame g t ->
            case model.play of
                Just p ->
                    if p.id /= g.id then
                        ( model, Cmd.none )

                    else
                        receive g (Time.posixToMillis t) p { model | now = Time.posixToMillis t }

                Nothing ->
                    ( model, Cmd.none )

        StartCall id ->
            ( { model | toast = Nothing, ringing = Nothing }, callOpen id )

        CallChanged v ->
            let
                now =
                    D.decodeValue (D.field "id" D.string) v |> Result.toMaybe

                ended =
                    model.call /= Nothing && now == Nothing && Maybe.andThen (.game >> Maybe.andThen .call >> Maybe.map .id) model.play == model.call

                next =
                    { model | call = now }

                ( told, tell ) =
                    case D.decodeValue (D.field "error" D.string) v of
                        Ok why ->
                            toast why next

                        Err _ ->
                            ( next, Cmd.none )
            in
            ( told
            , Cmd.batch
                [ tell
                , if ended then
                    inCall False

                  else
                    tellCall next
                ]
            )

        WsStatus up ->
            ( mapPlay (\p -> { p | connected = up }) model, Cmd.none )

        PointerDown pt ->
            withPlay model (pointerDown pt)

        PointerMove pt ->
            ( mapPlay
                (\p ->
                    case p.drag of
                        Just d ->
                            let
                                far =
                                    d.moved || abs (pt.x - d.x) + abs (pt.y - d.y) > 0.03
                            in
                            { p | drag = Just { d | x = pt.x, y = pt.y, moved = far } }

                        Nothing ->
                            p
                )
                model
            , Cmd.none
            )

        PointerUp pt ->
            withPlay model (pointerUp pt)

        Promote c ->
            withPlay model
                (\p g ->
                    case p.promotion of
                        Just ( from, to ) ->
                            sendMove (Chess.squareName from ++ Chess.squareName to ++ String.fromChar c) False { p | promotion = Nothing } g

                        Nothing ->
                            ( p, Cmd.none )
                )

        CancelPromotion ->
            ( mapPlay (\p -> { p | promotion = Nothing, selected = Nothing }) model, Cmd.none )

        Send kind ->
            ( mapPlay (\p -> { p | confirmResign = False }) model, action kind )

        Resign ->
            case model.play of
                Just p ->
                    if p.confirmResign then
                        ( mapPlay (\s -> { s | confirmResign = False }) model, action "resign" )

                    else
                        ( mapPlay (\s -> { s | confirmResign = True }) model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        PickPieces set ->
            ( { model | pieces = set }, savePieces set )

        TogglePieces ->
            ( { model | piecesOpen = not model.piecesOpen }, Cmd.none )

        Flip ->
            ( mapPlay (\p -> { p | flip = not p.flip }) model, Cmd.none )

        ViewPly ply ->
            ( mapPlay (\p -> { p | viewing = normalizeView p ply, selected = Nothing, animate = False }) model, Cmd.none )

        Step d ->
            ( mapPlay (step d) model, Cmd.none )

        KeyDown k ->
            case k of
                "ArrowLeft" ->
                    ( mapPlay (step -1) model, Cmd.none )

                "ArrowRight" ->
                    ( mapPlay (step 1) model, Cmd.none )

                "ArrowUp" ->
                    ( mapPlay (\p -> { p | viewing = normalizeView p (Just 0) }) model, Cmd.none )

                "ArrowDown" ->
                    ( mapPlay (\p -> { p | viewing = Nothing }) model, Cmd.none )

                "Escape" ->
                    if model.piecesOpen then
                        ( { model | piecesOpen = False }, Cmd.none )

                    else
                        ( mapPlay (\p -> { p | selected = Nothing, promotion = Nothing, confirmResign = False }) model, Cmd.none )

                "f" ->
                    ( mapPlay (\p -> { p | flip = not p.flip }) model, Cmd.none )

                _ ->
                    ( model, Cmd.none )

        Copy ->
            ( mapPlay (\p -> { p | copied = True }) model
            , Cmd.batch [ copyText (gameUrl model), Task.perform (\_ -> Uncopy) (Process.sleep 1800) ]
            )

        Share ->
            ( model, shareLink { title = "Play chess with me", url = gameUrl model } )

        Uncopy ->
            ( mapPlay (\p -> { p | copied = False }) model, Cmd.none )

        CloseOverlay ->
            ( mapPlay (\p -> { p | overlayClosed = True }) model, Cmd.none )

        JoinNameInput s ->
            ( mapPlay (\p -> { p | joinName = oneWord s }) model, Cmd.none )

        Join ->
            case model.play of
                Just p ->
                    if String.trim p.joinName == myName model || String.trim p.joinName == "" then
                        ( mapPlay (\s -> { s | joining = True }) model, action "join" )

                    else
                        ( mapPlay (\s -> { s | joining = True }) model, Api.setName p.joinName JoinNameSaved )

                Nothing ->
                    ( model, Cmd.none )

        JoinNameSaved (Ok player) ->
            ( setPlayer player model, action "join" )

        JoinNameSaved (Err e) ->
            toast e (mapPlay (\s -> { s | joining = False }) model)

        AccountMode m ->
            let
                a =
                    model.account
            in
            ( { model
                | account =
                    { a
                        | mode = m
                        , error = Nothing
                        , name =
                            -- A guest's own name is the one to claim, not to sign in with.
                            if m == a.mode then
                                a.name

                            else if m == Claiming then
                                myName model

                            else if a.name == myName model then
                                ""

                            else
                                a.name
                    }
              }
            , Cmd.none
            )

        AccountName s ->
            let
                a =
                    model.account
            in
            ( { model | account = { a | name = oneWord s } }, Cmd.none )

        PasswordInput s ->
            let
                a =
                    model.account
            in
            ( { model | account = { a | password = s } }, Cmd.none )

        SubmitAccount ->
            let
                a =
                    model.account

                call =
                    case a.mode of
                        Claiming ->
                            Api.claim

                        SigningIn ->
                            Api.signIn
            in
            ( { model | account = { a | busy = True, error = Nothing } }, call a.name a.password AccountDone )

        AccountDone (Ok p) ->
            let
                a =
                    model.account

                done =
                    case a.mode of
                        Claiming ->
                            p.name ++ " is yours. Sign in with that name and your password on any device. There's no email, so remember your password: it can't be reset."

                        SigningIn ->
                            "Welcome back, " ++ p.name ++ ". Your games from this browser are in your account now."
            in
            ( setPlayer p
                { model
                    | account = { a | busy = False, password = "", done = Just done }

                    -- Signing in: the account's preferences win over this browser's.
                    , prefsUnsaved = model.prefsUnsaved && (a.mode == Claiming || p.prefs == Nothing)
                }
            , Cmd.batch [ Api.me GotMe, Api.leaderboard GotLeaderboard ]
            )

        AccountDone (Err e) ->
            let
                a =
                    model.account
            in
            ( { model | account = { a | busy = False, error = Just e } }, Cmd.none )

        SignOut ->
            ( model, Api.signOut SignedOut )

        SignedOut (Ok _) ->
            ( { model | account = emptyAccount, leaderboard = Nothing }, Cmd.batch [ Api.me GotMe, Nav.pushUrl model.key "/" ] )

        SignedOut (Err e) ->
            toast e model

        ChatInput t ->
            case model.play of
                Just p ->
                    -- Tell the other side we're typing, at most every 2s.
                    if t /= "" && model.now - p.typingSentAt > 2000 then
                        ( mapPlay (\s -> { s | chatDraft = String.left 300 t, typingSentAt = model.now }) model
                        , wsSend (JE.object [ ( "type", JE.string "typing" ) ])
                        )

                    else
                        ( mapPlay (\s -> { s | chatDraft = String.left 300 t }) model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        SendChat ->
            case model.play of
                Just p ->
                    if String.trim p.chatDraft == "" then
                        ( model, Cmd.none )

                    else
                        ( mapPlay (\s -> { s | chatDraft = "" }) model
                        , wsSend (JE.object [ ( "type", JE.string "chat" ), ( "text", JE.string p.chatDraft ) ])
                        )

                Nothing ->
                    ( model, Cmd.none )

        LiveMessage v ->
            case D.decodeValue Api.liveDecoder v of
                Ok live ->
                    gotLive live model

                Err _ ->
                    ( model, checkVersion () )

        GotLeaderboard r ->
            ( { model | leaderboard = Just r }, Cmd.none )

        GotFriendCode r ->
            ( { model | friendCode = Result.toMaybe r }, Cmd.none )

        CopyFriendLink ->
            ( { model | linkCopied = True }
            , Cmd.batch [ copyText (friendUrl model), Task.perform (\_ -> UncopyFriendLink) (Process.sleep 1800) ]
            )

        UncopyFriendLink ->
            ( { model | linkCopied = False }, Cmd.none )

        ShareFriendLink ->
            ( model, shareLink { title = "Be my friend on Cheese", url = friendUrl model } )

        GotFriendLink r ->
            ( { model | friendLink = Just r }, Cmd.none )

        AddByLink code ->
            ( { model | adding = True }, Api.addByLink code AddedByLink )

        AddedByLink (Ok _) ->
            ( { model | adding = False }, Nav.pushUrl model.key "/" )

        AddedByLink (Err e) ->
            toast e { model | adding = False }

        AddFriend game ->
            ( model, Api.addFriend game FriendDone )

        SearchInput s ->
            let
                q =
                    oneWord s
            in
            ( { model
                | search = q
                , found =
                    if q == "" then
                        Nothing

                    else
                        model.found
              }
            , if q == "" then
                Cmd.none

              else
                Task.perform (\_ -> SearchDue q) (Process.sleep 250)
            )

        SearchDue q ->
            -- Only once they stop typing.
            ( model
            , if q == model.search then
                Api.searchNames q (Found q)

              else
                Cmd.none
            )

        Found q (Ok people) ->
            ( if q == model.search then
                { model | found = Just ( q, people ) }

              else
                model
            , Cmd.none
            )

        Found _ (Err e) ->
            toast e model

        AskFriend name ->
            ( model, Api.askFriend name FriendDone )

        AcceptFriend id ->
            ( model, Api.acceptFriend id FriendDone )

        RemoveFriend id ->
            let
                friends =
                    model.live |> Maybe.map (.friends >> List.filter (\f -> f.id == id && f.status == "friend")) |> Maybe.withDefault []
            in
            -- Ask before losing a friend, not before turning down a request.
            if List.isEmpty friends || model.removing == Just id then
                ( { model | removing = Nothing }, Api.removeFriend id FriendDone )

            else
                ( { model | removing = Just id }, Cmd.none )

        KeepFriend ->
            ( { model | removing = Nothing }, Cmd.none )

        FriendDone (Ok _) ->
            -- The live socket brings the new list.
            ( model, Cmd.none )

        FriendDone (Err e) ->
            toast e model

        InviteFriend id ->
            ( { model | inviting = Just id }, Api.invite { id = id, clock = model.clock, color = model.color } InviteMade )

        InviteMade (Ok game) ->
            ( { model | inviting = Nothing }, Nav.pushUrl model.key ("/g/" ++ game) )

        InviteMade (Err e) ->
            toast e { model | inviting = Nothing }

        AnswerInvite game accept ->
            ( { model | live = model.live |> Maybe.map (\l -> { l | invites = List.filter (\i -> i.game /= game) l.invites }) }
            , Api.answerInvite game accept (InviteAnswered accept)
            )

        InviteAnswered True (Ok game) ->
            ( model, Nav.pushUrl model.key ("/g/" ++ game) )

        InviteAnswered False (Ok _) ->
            ( model, Cmd.none )

        InviteAnswered _ (Err e) ->
            toast e model

        DismissToast n ->
            if Maybe.map Tuple.first model.toast == Just n then
                ( { model | toast = Nothing }, Cmd.none )

            else
                ( model, Cmd.none )


{-| The server couldn't be reached: only the computer (on this device) is on.
-}
offline : Model -> Bool
offline model =
    not model.online || (model.me == Nothing && model.loadError /= Nothing)


myName : Model -> String
myName model =
    model.me |> Maybe.map (.player >> .name) |> Maybe.withDefault ""


andThen : (Model -> ( Model, Cmd Msg )) -> ( Model, Cmd Msg ) -> ( Model, Cmd Msg )
andThen f ( model, cmd ) =
    let
        ( m, more ) =
            f model
    in
    ( m, Cmd.batch [ cmd, more ] )


{-| You changed a preference: use it, and keep it here and on the server.
-}
changePrefs : (Api.Prefs -> Api.Prefs) -> Model -> ( Model, Cmd Msg )
changePrefs f model =
    usePrefs (f model.prefs) { model | prefsUnsaved = True }
        |> andThen sendPrefs


{-| The server's copy arrived. It wins, unless this browser has a change that
never reached the server (made offline, say).
-}
syncPrefs : Maybe Api.Prefs -> Model -> ( Model, Cmd Msg )
syncPrefs theirs model =
    if model.prefsUnsaved then
        sendPrefs model

    else
        case theirs of
            Just p ->
                if p == model.prefs then
                    ( model, Cmd.none )

                else
                    usePrefs p model

            Nothing ->
                ( model, Cmd.none )


usePrefs : Api.Prefs -> Model -> ( Model, Cmd Msg )
usePrefs prefs model =
    let
        m =
            { model | prefs = prefs }
    in
    (case m.play of
        Just p ->
            autoHint m p |> Tuple.mapFirst (\p2 -> { m | play = Just p2 })

        Nothing ->
            ( m, Cmd.none )
    )
        |> andThen keepPrefs


keepPrefs : Model -> ( Model, Cmd Msg )
keepPrefs model =
    ( model, savePrefs (JE.object [ ( "prefs", Api.prefsJson model.prefs ), ( "unsaved", JE.bool model.prefsUnsaved ) ]) )


{-| One at a time, so quick changes can't arrive out of order.
-}
sendPrefs : Model -> ( Model, Cmd Msg )
sendPrefs model =
    if model.prefsSending then
        ( model, Cmd.none )

    else
        ( { model | prefsSending = True }, Api.setPrefs model.prefs (PrefsSaved model.prefs) )


seenChat : PlayState -> PlayState
seenChat p =
    { p | chatSeen = p.game |> Maybe.map (.chat >> List.length) |> Maybe.withDefault 0 }


setPlayer : Api.Player -> Model -> Model
setPlayer p model =
    { model | me = Maybe.map (\m -> { m | player = p }) model.me }


toast : String -> Model -> ( Model, Cmd Msg )
toast text model =
    let
        n =
            model.toastSeq + 1
    in
    ( { model | toast = Just ( n, text ), toastSeq = n }
    , Task.perform (\_ -> DismissToast n) (Process.sleep 3500)
    )


{-| A toast that joins the call. It stays a while: the button by their name
may be scrolled away.
-}
ring : String -> String -> Model -> ( Model, Cmd Msg )
ring text call model =
    let
        n =
            model.toastSeq + 1
    in
    ( { model | toast = Just ( n, text ), toastSeq = n, ringing = Just ( n, call ) }
    , Cmd.batch [ sound "call", Task.perform (\_ -> DismissToast n) (Process.sleep 12000) ]
    )


{-| Names are one word: spaces go as they're typed (phones add them).
-}
oneWord : String -> String
oneWord =
    String.words >> String.concat


{-| Opens the live socket for this player, afresh if it's someone new here
(signed in or out).
-}
goLive : Int -> Model -> ( Model, Cmd Msg )
goLive id model =
    if model.liveId == Just id then
        ( model, Cmd.none )

    else
        ( { model | liveId = Just id, live = Nothing, friendCode = Nothing }
        , Cmd.batch [ liveAs id, Api.friendCode GotFriendCode ]
        )


{-| Friends news: ring for a new invite, and say who's asked or accepted.
-}
gotLive : Api.Live -> Model -> ( Model, Cmd Msg )
gotLive live model =
    let
        next =
            { model | live = Just live }

        rings =
            model.live |> Maybe.map (.invites >> List.map .game) |> Maybe.withDefault []

        ringing =
            if List.any (\i -> not (List.member i.game rings) && model.route /= Play i.game) live.invites then
                sound "call"

            else
                Cmd.none

        news before f =
            case ( f.status, before |> List.filter (\b -> b.id == f.id) |> List.head |> Maybe.map .status ) of
                ( "friend", Just "friend" ) ->
                    Nothing

                ( "friend", _ ) ->
                    Just ("You and " ++ f.name ++ " are friends now")

                ( "incoming", Nothing ) ->
                    Just (f.name ++ " wants to be friends")

                _ ->
                    Nothing

        ( told, tell ) =
            case model.live |> Maybe.andThen (\old -> List.head (List.filterMap (news old.friends) live.friends)) of
                Just t ->
                    toast t next

                Nothing ->
                    ( next, Cmd.none )
    in
    ( told, Cmd.batch [ ringing, tell ] )


friendUrl : Model -> String
friendUrl model =
    model.origin ++ "/f/" ++ Maybe.withDefault "" model.friendCode


{-| Friends inviting you to a game you don't already have open.
-}
openInvites : Model -> List Api.Invite
openInvites model =
    if offline model then
        []

    else
        model.live |> Maybe.map .invites |> Maybe.withDefault [] |> List.filter (\i -> model.route /= Play i.game)


gameUrl : Model -> String
gameUrl model =
    model.origin ++ "/g/" ++ (model.play |> Maybe.map .id |> Maybe.withDefault "")


mapPlay : (PlayState -> PlayState) -> Model -> Model
mapPlay f model =
    { model | play = Maybe.map f model.play }


withPlay : Model -> (PlayState -> Game -> ( PlayState, Cmd Msg )) -> ( Model, Cmd Msg )
withPlay model f =
    case model.play of
        Just p ->
            case p.game of
                Just g ->
                    let
                        ( p2, cmd ) =
                            f p g
                    in
                    ( { model | play = Just p2 }, cmd )

                Nothing ->
                    ( model, Cmd.none )

        Nothing ->
            ( model, Cmd.none )


action : String -> Cmd Msg
action kind =
    wsSend (JE.object [ ( "type", JE.string kind ) ])


inCall : Bool -> Cmd Msg
inCall on =
    wsSend (JE.object [ ( "type", JE.string "call" ), ( "on", JE.bool on ) ])


{-| Let the opponent know we're in the call, if the server doesn't have it:
we just joined, the socket is new, or this is the rematch.
-}
tellCall : Model -> Cmd Msg
tellCall model =
    case model.play |> Maybe.andThen .game |> Maybe.andThen .call of
        Just c ->
            if model.call == Just c.id && not c.you then
                inCall True

            else
                Cmd.none

        Nothing ->
            Cmd.none


normalizeView : PlayState -> Maybe Int -> Maybe Int
normalizeView p ply =
    let
        last =
            p.game |> Maybe.map (.moves >> List.length) |> Maybe.withDefault 0
    in
    case ply of
        Just n ->
            if n >= last then
                Nothing

            else
                Just (max 0 n)

        Nothing ->
            Nothing


step : Int -> PlayState -> PlayState
step d p =
    let
        last =
            p.game |> Maybe.map (.moves >> List.length) |> Maybe.withDefault 0

        current =
            Maybe.withDefault last p.viewing
    in
    { p | viewing = normalizeView p (Just (current + d)), selected = Nothing, animate = d == 1 }


{-| A new snapshot from the server: play the right sound, follow a
rematch, and drop whatever we drew ahead of the server.
-}
receive : Game -> Int -> PlayState -> Model -> ( Model, Cmd Msg )
receive g at p model =
    let
        prev =
            p.game

        prevMoves =
            prev |> Maybe.map (.moves >> List.length) |> Maybe.withDefault -1

        newMoves =
            List.length g.moves

        lastUci =
            List.head (List.reverse g.moves)

        mine =
            case ( p.sent, lastUci ) of
                ( Just ( uci, _ ), Just l ) ->
                    uci == l

                _ ->
                    False

        dropped =
            case p.sent of
                Just ( _, d ) ->
                    mine && d

                Nothing ->
                    False

        moved =
            prev /= Nothing && newMoves > prevMoves

        prevBoard =
            prev |> Maybe.andThen (.boards >> List.reverse >> List.head) |> Maybe.withDefault ""

        newBoard =
            List.head (List.reverse g.boards) |> Maybe.withDefault ""

        pieces b =
            String.length (String.filter Char.isAlpha b)

        moveSound =
            if not moved || mine then
                Cmd.none

            else if g.check /= Nothing then
                sound "check"

            else if pieces newBoard < pieces prevBoard then
                sound "capture"

            else
                sound "move"

        statusSound =
            case ( Maybe.map .status prev, g.status ) of
                ( Just Waiting, Active ) ->
                    sound "start"

                ( Just Active, Over ) ->
                    sound "end"

                _ ->
                    Cmd.none

        chatSound =
            case ( prev, List.head (List.reverse g.chat) ) of
                ( Just old, Just newest ) ->
                    if not newest.mine && List.length g.chat > List.length old.chat then
                        sound "chat"

                    else
                        Cmd.none

                _ ->
                    Cmd.none

        follow =
            -- Players and people watching alike go on to the rematch.
            case ( Maybe.andThen .rematchId prev, g.rematchId ) of
                ( Nothing, Just id ) ->
                    if prev /= Nothing then
                        Nav.pushUrl model.key ("/g/" ++ id)

                    else
                        Cmd.none

                _ ->
                    Cmd.none

        stillSelected =
            case p.selected of
                Just sq ->
                    if List.isEmpty (Chess.destinations g.legal sq) then
                        Nothing

                    else
                        Just sq

                Nothing ->
                    Nothing

        newToast =
            case ( prev, List.head (List.reverse g.chat) ) of
                ( Just old, Just newest ) ->
                    if not newest.mine && List.length g.chat > List.length old.chat then
                        Just ( newest, at )

                    else
                        p.toast

                _ ->
                    p.toast

        p2 =
            { p
                | game = Just g
                , toast = newToast
                , chatSeen =
                    if model.prefs.chat || prev == Nothing then
                        List.length g.chat

                    else
                        p.chatSeen
                , receivedAt = at
                , optimistic = Nothing
                , sent = Nothing
                , animate = moved && not dropped
                , selected = stillSelected
                , joining = False
                , typingUntil =
                    if List.length g.chat > (prev |> Maybe.map (.chat >> List.length) |> Maybe.withDefault 0) then
                        0

                    else
                        p.typingUntil
                , overlayClosed = p.overlayClosed && g.status == Over
                , viewing =
                    if moved || newMoves < prevMoves then
                        Nothing

                    else
                        p.viewing
                , hintLevel =
                    if newMoves /= prevMoves then
                        0

                    else
                        p.hintLevel
                , arrow =
                    if newMoves /= prevMoves then
                        Nothing

                    else
                        p.arrow
                , confirmResign = p.confirmResign && g.status == Active
            }

        p3 =
            if g.status == Over && Maybe.map .status prev == Just Active then
                { p2 | overlayClosed = False }

            else
                p2

        ( p4, hintCmd ) =
            autoHint model p3

        calling =
            model.calls
                && (Maybe.andThen .call prev |> Maybe.map .them)
                == Just False
                && Maybe.map .them g.call
                == Just True
                && Maybe.map .id g.call
                /= model.call

        next =
            { model | play = Just p4 }

        ( rung, ringCmd ) =
            case ( calling, g.call ) of
                ( True, Just c ) ->
                    ring (Maybe.withDefault (theirName g) (List.head c.others) ++ " is on video") c.id next

                _ ->
                    ( next, Cmd.none )
    in
    ( rung, Cmd.batch [ moveSound, statusSound, chatSound, follow, hintCmd, ringCmd, tellCall next ] )


theirName : Game -> String
theirName g =
    (if g.you == Just "white" then
        g.black

     else
        g.white
    )
        |> Maybe.map .name
        |> Maybe.withDefault "Your opponent"


{-| With the coach's help on, a coached game shows the hint and the best
move on your turn without asking: ask the coach once per position.
-}
autoHint : Model -> PlayState -> ( PlayState, Cmd Msg )
autoHint model p =
    case p.game of
        Just g ->
            let
                ply =
                    List.length g.moves

                fresh =
                    g.hint |> Maybe.map (\h -> h.ply == ply) |> Maybe.withDefault False
            in
            if helping model g && g.status == Active && g.you == Just g.turn && not fresh && p.hintAsked /= Just ply then
                ( { p | hintAsked = Just ply }, action "hint" )

            else
                ( p, Cmd.none )

        Nothing ->
            ( p, Cmd.none )


helping : Model -> Game -> Bool
helping model g =
    model.prefs.coachHelp && g.coached


{-| The play state as the views see it: with the coach's help on, the hint
and the move are always showing.
-}
withHelp : Model -> PlayState -> PlayState
withHelp model p =
    case p.game of
        Just g ->
            if helping model g then
                { p | hintLevel = 2, coachHelp = True }

            else
                p

        Nothing ->
            p


canMove : PlayState -> Game -> Bool
canMove p g =
    g.status == Active && g.you == Just g.turn && p.viewing == Nothing && p.optimistic == Nothing && p.promotion == Nothing


blackBottom : PlayState -> Game -> Bool
blackBottom p g =
    (g.you == Just "black") /= p.flip


toSquare : Bool -> Point -> Maybe Int
toSquare flipped pt =
    let
        col =
            floor (pt.x * 8)

        row =
            floor (pt.y * 8)
    in
    if col < 0 || col > 7 || row < 0 || row > 7 then
        Nothing

    else if flipped then
        Just (row * 8 + (7 - col))

    else
        Just ((7 - row) * 8 + col)


liveBoard : PlayState -> Game -> String
liveBoard p g =
    case p.optimistic of
        Just b ->
            b

        Nothing ->
            List.head (List.reverse g.boards) |> Maybe.withDefault ""


mineAt : String -> Game -> Int -> Bool
mineAt board g sq =
    case Chess.pieceAt board sq of
        Just c ->
            Just (Chess.pieceColor c) == g.you

        Nothing ->
            False


pointerDown : Point -> PlayState -> Game -> ( PlayState, Cmd Msg )
pointerDown pt p g =
    case toSquare (blackBottom p g) pt of
        Nothing ->
            ( p, Cmd.none )

        Just sq ->
            if not (canMove p g) then
                ( { p | selected = Nothing }, Cmd.none )

            else
                let
                    board =
                        liveBoard p g

                    targets =
                        p.selected |> Maybe.map (Chess.destinations g.legal) |> Maybe.withDefault []
                in
                case p.selected of
                    Just from ->
                        if List.member sq targets then
                            tryMove from sq False p g

                        else if mineAt board g sq && sq /= from then
                            ( { p | selected = Just sq, drag = Just (Drag sq pt.x pt.y False) }, Cmd.none )

                        else if sq == from then
                            ( { p | drag = Just (Drag sq pt.x pt.y False) }, Cmd.none )

                        else
                            ( { p | selected = Nothing }, Cmd.none )

                    Nothing ->
                        if mineAt board g sq then
                            ( { p | selected = Just sq, drag = Just (Drag sq pt.x pt.y False) }, Cmd.none )

                        else
                            ( p, Cmd.none )


pointerUp : Point -> PlayState -> Game -> ( PlayState, Cmd Msg )
pointerUp pt p g =
    case p.drag of
        Just d ->
            let
                released =
                    { p | drag = Nothing }
            in
            if not d.moved then
                ( released, Cmd.none )

            else
                case toSquare (blackBottom p g) pt of
                    Just sq ->
                        if List.member sq (Chess.destinations g.legal d.from) then
                            tryMove d.from sq True released g

                        else
                            ( released, Cmd.none )

                    Nothing ->
                        ( released, Cmd.none )

        Nothing ->
            ( p, Cmd.none )


tryMove : Int -> Int -> Bool -> PlayState -> Game -> ( PlayState, Cmd Msg )
tryMove from to dropped p g =
    if Chess.isPromotion g.legal from to then
        ( { p | promotion = Just ( from, to ), drag = Nothing }, Cmd.none )

    else
        sendMove (Chess.squareName from ++ Chess.squareName to) dropped p g


sendMove : String -> Bool -> PlayState -> Game -> ( PlayState, Cmd Msg )
sendMove uci dropped p g =
    let
        board =
            liveBoard p g

        after =
            Chess.applyMove uci board

        count b =
            String.length (String.filter Char.isAlpha b)

        s =
            if count after < count board then
                "capture"

            else
                "move"
    in
    ( { p | optimistic = Just after, sent = Just ( uci, dropped ), selected = Nothing, drag = Nothing, animate = not dropped }
    , Cmd.batch [ wsSend (JE.object [ ( "type", JE.string "move" ), ( "uci", JE.string uci ) ]), sound s ]
    )



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions model =
    let
        ticking =
            case model.play |> Maybe.andThen .game |> Maybe.andThen .clock of
                Just c ->
                    c.running /= Nothing

                Nothing ->
                    False
    in
    let
        typingShown =
            model.play |> Maybe.map (\p -> p.typingUntil > model.now || (p.toast |> Maybe.map (\( _, at ) -> model.now - at < 5000) |> Maybe.withDefault False)) |> Maybe.withDefault False
    in
    Sub.batch
        [ wsMessage WsMessage
        , wsStatus WsStatus
        , localGames GotLocalGames
        , netStatus NetStatus
        , callChanged CallChanged
        , liveMessage LiveMessage
        , if ticking then
            Time.every 100 Tick

          else if typingShown then
            Time.every 500 Tick

          else
            Time.every 2000 Tick
        , case model.play of
            Just _ ->
                Browser.Events.onKeyDown (D.map KeyDown keyIfNotTyping)

            Nothing ->
                Sub.none
        ]


keyIfNotTyping : D.Decoder String
keyIfNotTyping =
    D.map2 Tuple.pair (D.field "key" D.string) (D.at [ "target", "tagName" ] D.string)
        |> D.andThen
            (\( k, tag ) ->
                if tag == "INPUT" || tag == "TEXTAREA" then
                    D.fail "typing"

                else
                    D.succeed k
            )



-- VIEW


view : Model -> Browser.Document Msg
view model =
    { title =
        case ( openInvites model, model.route ) of
            ( i :: _, _ ) ->
                "● " ++ i.name ++ " wants to play · Cheese"

            ( _, Play _ ) ->
                gameTitle model

            ( _, Account ) ->
                "Your account · Cheese"

            ( _, Leaderboard ) ->
                "Leaderboard · Cheese"

            _ ->
                "Cheese · play chess with a friend"
    , body =
        [ div [ class "app" ]
            [ topbar model
            , main_ [ class "main" ]
                [ case model.route of
                    Home ->
                        viewHome model

                    Play _ ->
                        case model.play of
                            Just p ->
                                viewPlay model p

                            Nothing ->
                                text ""

                    Account ->
                        viewAccount model

                    Leaderboard ->
                        viewLeaderboard model

                    FriendLink code ->
                        viewFriendLink model code

                    NotFound ->
                        viewNotFound
                ]
            , viewInvite model
            , viewToast model
            ]
        ]
    }


gameTitle : Model -> String
gameTitle model =
    case model.play |> Maybe.andThen .game of
        Just g ->
            if g.status == Active && g.you == Just g.turn then
                "● Your move · Cheese"

            else
                seatName g.white "White" ++ " vs " ++ seatName g.black "Black" ++ " · Cheese"

        Nothing ->
            "Cheese"


seatName : Maybe Api.Seat -> String -> String
seatName seat fallback =
    seat |> Maybe.map .name |> Maybe.withDefault fallback


logo : Html msg
logo =
    a [ class "logo", A.href "/" ]
        [ span [ class "logo-mark" ] [ img [ A.src "/assets/icon.svg", A.alt "" ] [] ]
        , span [ class "logo-word" ] [ text "Cheese" ]
        ]


topbar : Model -> Html Msg
topbar model =
    header [ class "topbar" ]
        [ logo
        , case
            model.me
                |> Maybe.andThen
                    (\me ->
                        if offline model then
                            Nothing

                        else
                            Just me
                    )
          of
            Just me ->
                div [ class "topbar-right" ]
                    [ if me.player.claimed then
                        text ""

                      else
                        a [ class "save-link", A.href "/account" ] [ text "Claim your name" ]
                    , a [ classList [ ( "board-link", True ), ( "on", model.route == Leaderboard ) ], A.href "/leaderboard", A.attribute "aria-label" "Leaderboard" ]
                        [ trophy, span [] [ text "Leaderboard" ] ]
                    , a [ class "me-chip", A.href "/account", A.title "Your account" ]
                        [ avatar me.player.name
                        , span [ class "me-name" ] [ text me.player.name ]
                        ]
                    ]

            Nothing ->
                if offline model then
                    span [ class "offline-chip" ] [ text "Offline" ]

                else
                    text ""
        ]


{-| Inline style with CSS custom properties (`A.style` can't set those).
-}
vars : List ( String, String ) -> Attribute msg
vars pairs =
    A.attribute "style" (String.join ";" (List.map (\( k, v ) -> k ++ ":" ++ v) pairs))


avatar : String -> Html msg
avatar name =
    let
        hue =
            String.foldl (\c h -> modBy 360 (h * 31 + Char.toCode c)) 17 name

        initial =
            String.left 1 (String.trim name) |> String.toUpper
    in
    span [ class "avatar", vars [ ( "--hue", String.fromInt hue ) ] ] [ text initial ]


viewToast : Model -> Html Msg
viewToast model =
    case model.toast of
        Just ( n, t ) ->
            case
                model.ringing
                    |> Maybe.andThen
                        (\( m, call ) ->
                            if m == n then
                                Just call

                            else
                                Nothing
                        )
            of
                Just call ->
                    button [ class "toast toast-call", E.onClick (StartCall call) ] [ text t, span [ class "toast-join" ] [ text "Join" ] ]

                Nothing ->
                    div [ class "toast", A.attribute "role" "status", E.onClick (DismissToast n) ] [ text t ]

        Nothing ->
            text ""


viewNotFound : Html Msg
viewNotFound =
    section [ class "empty-page rise" ]
        [ h1 [] [ text "Nothing here" ]
        , p [] [ text "That page doesn't exist. Maybe the link got cut off?" ]
        , a [ class "btn btn-primary", A.href "/" ] [ text "Go home" ]
        ]



-- HOME


clockOptions : List String
clockOptions =
    [ "none", "1+0", "3+2", "5+0", "10+0", "15+10", "30+0" ]


clockLabel : String -> String
clockLabel c =
    case String.split "+" c of
        [ m, "0" ] ->
            m ++ " min"

        [ m, i ] ->
            m ++ " | " ++ i

        _ ->
            "No clock"


tcLabel : Int -> Int -> String
tcLabel base inc =
    let
        mins =
            if base < 60000 then
                String.fromFloat (toFloat base / 60000)

            else
                String.fromInt (base // 60000)
    in
    if inc == 0 then
        mins ++ " min"

    else
        mins ++ " | " ++ String.fromInt (inc // 1000)


viewHome : Model -> Html Msg
viewHome model =
    div [ class "home" ]
        [ section [ class "hero" ]
            [ if offline model then
                div [ class "hero-copy rise" ]
                    [ p [ class "eyebrow" ] [ text "Offline" ]
                    , h1 [] [ text "Play chess", br [] [], em [] [ text "with the computer." ] ]
                    , p [ class "lede" ] [ text "No connection, no problem. Play the computer, coach included, right here. Your games are saved on this device and added to your games when you're back online." ]
                    ]

              else
                div [ class "hero-copy rise" ]
                    [ p [ class "eyebrow" ] [ text "Online chess" ]
                    , h1 [] [ text "Play chess", br [] [], em [] [ text "with a friend." ] ]
                    , p [ class "lede" ] [ text "Start a game, send your friend the link, and play chess right in the browser. No sign up, no downloads. Your games are kept for you." ]
                    , viewNameRow model
                    , viewOnline model
                    ]
            , viewNewGame model
            ]
        , viewFriends model
        , viewGames model
        ]


{-| Friends who are here now, one tap from a game.
-}
viewOnline : Model -> Html Msg
viewOnline model =
    case model.live |> Maybe.map (.friends >> List.filter .online) |> Maybe.withDefault [] of
        [] ->
            text ""

        here ->
            div [ class "online-now" ]
                [ span [ class "tc-group-name" ] [ text "Online now" ]
                , div [ class "online-row" ]
                    (List.take 6 here
                        |> List.map
                            (\f ->
                                let
                                    pill label =
                                        [ friendAvatar f
                                        , span [ class "online-name" ] [ text f.name ]
                                        , span [ class "online-play" ] [ text label ]
                                        ]
                                in
                                case f.game of
                                    Just id ->
                                        a [ class "online-friend pop", A.href ("/g/" ++ id) ] (pill (watchLabel model id))

                                    Nothing ->
                                        button [ class "online-friend pop", E.onClick (InviteFriend f.id), A.disabled (model.inviting /= Nothing), A.title ("Play " ++ f.name) ] (pill "Play")
                            )
                    )
                ]


{-| What going to a friend's game is: watching it, unless it's with you.
-}
watchLabel : Model -> String -> String
watchLabel model id =
    if model.me |> Maybe.map (.games >> List.any (\g -> g.id == id)) |> Maybe.withDefault False then
        "Go back"

    else
        "Watch"


friendAvatar : Api.Friend -> Html msg
friendAvatar f =
    span [ class "avatar-wrap" ]
        [ avatar f.name
        , if f.status == "friend" then
            span [ classList [ ( "presence", True ), ( "on", f.online ) ] ] []

          else
            text ""
        ]


viewFriends : Model -> Html Msg
viewFriends model =
    case ( offline model, model.live ) of
        ( False, Just live ) ->
            let
                rank f =
                    case ( f.status, f.online ) of
                        ( "incoming", _ ) ->
                            0

                        ( "friend", True ) ->
                            1

                        ( "friend", False ) ->
                            2

                        _ ->
                            3

                online =
                    List.length (List.filter .online live.friends)
            in
            section [ class "games friends rise rise-3" ]
                [ div [ class "games-head" ]
                    [ h2 [] [ text "Friends" ]
                    , if List.isEmpty live.friends then
                        text ""

                      else
                        span [ class "muted" ] [ text (String.fromInt online ++ " online") ]
                    ]
                , if List.isEmpty live.friends then
                    text ""

                  else
                    Keyed.node "div" [ class "friend-list" ] (List.sortBy rank live.friends |> List.map (\f -> ( String.fromInt f.id, viewFriend model f )))
                , viewAddFriends model live
                ]

        _ ->
            text ""


viewFriend : Model -> Api.Friend -> Html Msg
viewFriend model f =
    let
        ( line, actions ) =
            case ( f.status, model.removing == Just f.id ) of
                ( "incoming", _ ) ->
                    ( text "Wants to be friends"
                    , [ button [ class "btn btn-small btn-ghost", E.onClick (RemoveFriend f.id) ] [ text "No" ]
                      , button [ class "btn btn-small btn-primary", E.onClick (AcceptFriend f.id) ] [ text "Accept" ]
                      ]
                    )

                ( "outgoing", _ ) ->
                    ( text "Asked to be friends"
                    , [ button [ class "btn btn-small btn-ghost", E.onClick (RemoveFriend f.id) ] [ text "Cancel" ] ]
                    )

                ( _, True ) ->
                    ( text "Remove from your friends?"
                    , [ button [ class "btn btn-small btn-ghost", E.onClick KeepFriend ] [ text "Keep" ]
                      , button [ class "btn btn-small btn-danger", E.onClick (RemoveFriend f.id) ] [ text "Remove" ]
                      ]
                    )

                _ ->
                    ( case ( f.online, f.game ) of
                        ( True, Just _ ) ->
                            text "Playing now"

                        ( True, Nothing ) ->
                            text "Online"

                        _ ->
                            text "Offline"
                    , [ case ( f.online, f.game ) of
                            ( True, Just id ) ->
                                a [ class "btn btn-small btn-primary", A.href ("/g/" ++ id) ] [ text (watchLabel model id) ]

                            ( True, Nothing ) ->
                                button [ class "btn btn-small btn-primary", E.onClick (InviteFriend f.id), A.disabled (model.inviting /= Nothing) ]
                                    [ text
                                        (if model.inviting == Just f.id then
                                            "Inviting…"

                                         else
                                            "Play"
                                        )
                                    ]

                            _ ->
                                text ""
                      , button [ class "friend-remove", E.onClick (RemoveFriend f.id), A.attribute "aria-label" ("Remove " ++ f.name) ] [ text "×" ]
                      ]
                    )
    in
    div [ classList [ ( "friend", True ), ( "away", f.status == "friend" && not f.online ) ] ]
        [ friendAvatar f
        , div [ class "friend-text" ]
            [ strong [] [ text f.name ]
            , span [ class "muted small" ] [ line ]
            ]
        , div [ class "friend-actions" ] actions
        ]


viewAddFriends : Model -> Api.Live -> Html Msg
viewAddFriends model live =
    div [ class "friend-add" ]
        [ p [ class "muted" ]
            [ text
                (if List.isEmpty live.friends then
                    "Add a friend, and when you're both here you can start a game with one tap."

                 else
                    "Games start with the clock and side picked above. "
                )
            ]
        , viewSearch model live
        , div [ class "friend-add-row" ]
            [ button [ class "btn btn-ghost", E.onClick CopyFriendLink, A.disabled (model.friendCode == Nothing) ]
                [ text
                    (if model.linkCopied then
                        "Copied ✓"

                     else
                        "Copy friend link"
                    )
                ]
            , button [ class "btn btn-ghost", E.onClick ShareFriendLink, A.disabled (model.friendCode == Nothing) ] [ text "Share…" ]
            ]
        , if List.isEmpty live.played then
            text ""

          else
            div [ class "friend-played" ]
                (span [ class "muted small" ] [ text "People you've played" ]
                    :: List.map (\p -> button [ class "tc", E.onClick (AddFriend p.game), A.title ("Ask " ++ p.name ++ " to be friends") ] [ text ("+ " ++ p.name) ]) live.played
                )
        ]


{-| Finding people by the name they claimed.
-}
viewSearch : Model -> Api.Live -> Html Msg
viewSearch model live =
    let
        standing id =
            live.friends |> List.filter (\f -> f.id == id) |> List.head |> Maybe.map .status

        person ( id, name ) =
            div [ class "found" ]
                [ avatar name
                , strong [ class "friend-text" ] [ text name ]
                , case standing id of
                    Just "friend" ->
                        span [ class "muted small" ] [ text "Friends ✓" ]

                    Just "outgoing" ->
                        span [ class "muted small" ] [ text "Asked ✓" ]

                    Just _ ->
                        button [ class "btn btn-small btn-primary", E.onClick (AcceptFriend id) ] [ text "Accept" ]

                    Nothing ->
                        button [ class "btn btn-small btn-primary", E.onClick (AskFriend name), A.attribute "aria-label" ("Add " ++ name) ] [ text "Add" ]
                ]
    in
    div [ class "friend-search" ]
        [ input
            [ A.type_ "search"
            , A.value model.search
            , E.onInput SearchInput
            , A.maxlength 24
            , A.placeholder "Find someone by name"
            , A.attribute "aria-label" "Find someone by name"
            , A.attribute "autocomplete" "off"
            , A.attribute "autocapitalize" "off"
            , A.attribute "spellcheck" "false"
            ]
            []
        , case model.found of
            Just ( q, [] ) ->
                p [ class "muted small" ] [ text ("Nobody has claimed a name like “" ++ q ++ "”. Send them your friend link instead.") ]

            Just ( _, people ) ->
                div [ class "found-list" ] (List.map person people)

            Nothing ->
                text ""
        , case model.me of
            Just me ->
                if me.player.claimed then
                    text ""

                else
                    p [ class "muted small" ] [ a [ class "friend-watch", A.href "/account" ] [ text "Claim your name" ], text " so friends can find you too." ]

            Nothing ->
                text ""
        ]


{-| Someone's friend link (`/f/{code}`).
-}
viewFriendLink : Model -> String -> Html Msg
viewFriendLink model code =
    let
        home =
            a [ class "btn btn-primary btn-big", A.href "/" ] [ text "Go to your friends" ]
    in
    case model.friendLink of
        Nothing ->
            text ""

        Just (Err e) ->
            section [ class "empty-page rise" ] [ h1 [] [ text "Hmm" ], p [] [ text e ], a_ "/" "Go home" ]

        Just (Ok ( name, "you" )) ->
            section [ class "card friend-card rise" ]
                [ avatar name
                , h1 [] [ text "This is your friend link" ]
                , p [ class "muted" ] [ text "Send it to someone you'd like to play. When they open it, you'll be friends." ]
                , button [ class "btn btn-primary btn-big", E.onClick ShareFriendLink, A.disabled (model.friendCode == Nothing) ] [ text "Share…" ]
                ]

        Just (Ok ( name, "friend" )) ->
            section [ class "card friend-card rise" ]
                [ avatar name, h1 [] [ text ("You and " ++ name ++ " are friends") ], home ]

        Just (Ok ( name, _ )) ->
            section [ class "card friend-card rise" ]
                [ avatar name
                , h1 [] [ text ("Be friends with " ++ name ++ "?") ]
                , p [ class "muted" ] [ text "You'll see when each other is online, and can start a game with one tap." ]
                , viewNameRow model
                , button [ class "btn btn-primary btn-big", E.onClick (AddByLink code), A.disabled (model.adding || model.me == Nothing) ] [ text ("Add " ++ name) ]
                ]


{-| A friend is waiting for you to play.
-}
viewInvite : Model -> Html Msg
viewInvite model =
    case openInvites model of
        i :: _ ->
            div [ class "invite-wrap" ]
                [ div [ class "invite-pop", A.attribute "role" "alertdialog", A.attribute "aria-label" (i.name ++ " wants to play") ]
                    [ avatar i.name
                    , div [ class "friend-text" ]
                        [ strong [] [ text (i.name ++ " wants to play") ]
                        , span [ class "muted small" ]
                            [ text ((i.clock |> Maybe.map (\( b, inc ) -> tcLabel b inc) |> Maybe.withDefault "No clock") ++ " · you play " ++ capitalize i.you) ]
                        ]
                    , div [ class "friend-actions" ]
                        [ button [ class "btn btn-small btn-ghost", E.onClick (AnswerInvite i.game False) ] [ text "Not now" ]
                        , button [ class "btn btn-small btn-primary", E.onClick (AnswerInvite i.game True) ] [ text "Play" ]
                        ]
                    ]
                ]

        [] ->
            text ""


viewNameRow : Model -> Html Msg
viewNameRow model =
    case model.me of
        Nothing ->
            if offline model then
                text ""

            else
                div [ class "name-row skeleton" ] []

        Just me ->
            if model.editingName then
                Html.form [ class "name-row editing", E.onSubmit SaveName ]
                    [ avatar model.nameDraft
                    , input
                        [ A.value model.nameDraft
                        , E.onInput NameInput
                        , A.maxlength 24
                        , A.autofocus True
                        , A.id "name-input"
                        , A.attribute "aria-label" "Your name"
                        , E.onBlur SaveName
                        ]
                        []
                    , button [ class "btn btn-small btn-primary", A.type_ "submit" ] [ text "Save" ]
                    ]

            else
                button [ class "name-row", E.onClick EditName ]
                    [ avatar me.player.name
                    , span [ class "name-label" ] [ span [ class "muted" ] [ text "Playing as " ], strong [] [ text me.player.name ] ]
                    , span [ class "edit-hint" ] [ pencil, text "Change" ]
                    ]


viewNewGame : Model -> Html Msg
viewNewGame model =
    let
        off =
            offline model
    in
    section [ class "card new-game rise rise-2" ]
        [ h2 []
            [ text
                (if off then
                    "Play the computer"

                 else
                    "New game"
                )
            ]
        , p [ class "muted new-game-sub" ] [ text (gameSummary model) ]
        , if off then
            -- Games with friends need the server.
            text ""

          else
            button [ class "btn btn-primary btn-big", E.onClick Create, A.disabled (model.creating || model.me == Nothing) ]
                [ if model.creating then
                    text "Setting up the board…"

                  else
                    text "Start game"
                ]
        , div [ class "vs-computer" ]
            [ if off then
                text ""

              else
                span [ class "vs-label" ] [ text "or play the computer" ]
            , div [ class "level-row" ]
                (botLevels
                    |> List.map
                        (\( level, name, hint ) ->
                            button [ class "level-btn", E.onClick (CreateBot level), A.disabled (model.creating || (model.me == Nothing && not (offline model))), A.title ("Play " ++ name) ]
                                [ span [ class "level-meter", A.attribute "aria-hidden" "true" ]
                                    (List.range 1 3 |> List.map (\i -> span [ classList [ ( "on", i <= level ) ] ] []))
                                , span [ class "level-name" ] [ text name ]
                                , span [ class "level-hint" ] [ text hint ]
                                ]
                        )
                )
            , button
                [ classList [ ( "coach-toggle", True ), ( "on", model.prefs.coach ) ]
                , E.onClick ToggleCoach
                , A.attribute "role" "switch"
                , A.attribute "aria-checked"
                    (if model.prefs.coach then
                        "true"

                     else
                        "false"
                    )
                ]
                [ span [ class "switch", A.attribute "aria-hidden" "true" ] [ span [] [] ]
                , span [ class "coach-toggle-text" ]
                    [ span [ class "coach-toggle-name" ] [ text "Coach me" ]
                    , span [ class "coach-toggle-hint" ] [ text "Notes on every move, hints and take-backs. No clock." ]
                    ]
                ]
            ]
        , div [ class "options" ]
            [ if off then
                text ""

              else
                span [ class "tc-group-name" ] [ text "Clock" ]
            , if off then
                text ""

              else
                div [ class "tc-row" ]
                    (clockOptions
                        |> List.map
                            (\c ->
                                button
                                    [ classList [ ( "tc", True ), ( "on", model.clock == c ) ]
                                    , E.onClick (PickClock c)
                                    , A.attribute "aria-pressed"
                                        (if model.clock == c then
                                            "true"

                                         else
                                            "false"
                                        )
                                    ]
                                    [ text (clockLabel c) ]
                            )
                    )
            , span [ class "tc-group-name" ] [ text "Play as" ]
            , div [ class "color-row" ]
                ([ ( "white", "White", "wK" ), ( "random", "Random", "" ), ( "black", "Black", "bK" ) ]
                    |> List.map
                        (\( v, label, piece ) ->
                            button [ classList [ ( "color-btn", True ), ( "on", model.color == v ) ], E.onClick (PickColor v), A.title label ]
                                [ if piece == "" then
                                    span [ class "half-king" ] [ img [ A.src (pieceSrc model.pieces "wK"), A.alt "" ] [], img [ A.src (pieceSrc model.pieces "bK"), A.alt "" ] [] ]

                                  else
                                    img [ A.src (pieceSrc model.pieces piece), A.alt "" ] []
                                , span [] [ text label ]
                                ]
                        )
                )
            , span [ class "tc-group-name" ] [ text "Pieces" ]
            , viewPieceTiles model
            ]
        ]



-- PIECES


type alias PieceSet =
    { id : String, name : String, note : String }


{-| Every set in static/pieces/, in the order the picker shows them.
-}
pieceSets : List PieceSet
pieceSets =
    [ { id = "classic", name = "Classic", note = "Merida, the club favourite" }
    , { id = "cheese", name = "Cheddar & Gouda", note = "Our own: cheddar against red wax" }
    , { id = "toybox", name = "Toy box", note = "Chunky painted wood" }
    , { id = "storybook", name = "Storybook", note = "Castles, crosiers and crowns" }
    , { id = "crystal", name = "Crystal", note = "Cut glass and spikes" }
    , { id = "celtic", name = "Celtic", note = "Tall, carved and calm" }
    , { id = "papercut", name = "Papercut", note = "Folded paper shadows" }
    , { id = "blocks", name = "Blocks", note = "Stamped like a woodcut" }
    , { id = "glyphs", name = "Glyphs", note = "Tiny pictograms" }
    , { id = "abstract", name = "Abstract", note = "Shapes only. Good luck" }
    ]


pieceSrc : String -> String -> String
pieceSrc set code =
    "/assets/pieces/" ++ set ++ "/" ++ code ++ ".svg"


viewPieceTiles : Model -> Html Msg
viewPieceTiles model =
    div [ class "piece-tiles", A.attribute "role" "radiogroup", A.attribute "aria-label" "Piece set" ]
        (pieceSets
            |> List.map
                (\ps ->
                    button
                        [ classList [ ( "piece-tile", True ), ( "on", model.pieces == ps.id ) ]
                        , E.onClick (PickPieces ps.id)
                        , A.attribute "role" "radio"
                        , A.attribute "aria-checked"
                            (if model.pieces == ps.id then
                                "true"

                             else
                                "false"
                            )
                        , A.title ps.note
                        ]
                        [ span [ class "tile-board" ]
                            (List.indexedMap
                                (\i code ->
                                    span [ classList [ ( "tile-sq", True ), ( "light", modBy 2 i == 0 ) ] ]
                                        [ img [ A.src (pieceSrc ps.id code), A.alt "", A.attribute "loading" "lazy" ] [] ]
                                )
                                [ "wN", "bQ", "bK", "wB" ]
                            )
                        , span [ class "tile-name" ] [ text ps.name ]
                        ]
                )
        )


viewPiecesSheet : Model -> Html Msg
viewPiecesSheet model =
    if model.piecesOpen then
        div [ class "sheet-wrap" ]
            [ div [ class "sheet-scrim", E.onClick TogglePieces ] []
            , div [ class "sheet", A.attribute "role" "dialog", A.attribute "aria-label" "Pick your pieces" ]
                [ div [ class "sheet-head" ]
                    [ h2 [] [ text "Pieces" ]
                    , button [ class "sheet-close", E.onClick TogglePieces, A.attribute "aria-label" "Close" ] [ text "×" ]
                    ]
                , p [ class "muted sheet-sub" ] [ text (currentNote model) ]
                , viewPieceTiles model
                ]
            ]

    else
        text ""


currentNote : Model -> String
currentNote model =
    pieceSets |> List.filter (\ps -> ps.id == model.pieces) |> List.head |> Maybe.map .note |> Maybe.withDefault ""


botLevels : List ( Int, String, String )
botLevels =
    [ ( 1, "Mild", "Easy" ), ( 2, "Sharp", "Medium" ), ( 3, "Extra sharp", "Hard" ) ]


gameSummary : Model -> String
gameSummary model =
    let
        side =
            case model.color of
                "white" ->
                    "you play White"

                "black" ->
                    "you play Black"

                _ ->
                    "colours picked at random"
    in
    if offline model then
        "Pick a level. " ++ capitalize side ++ ". No connection needed."

    else
        clockLabel model.clock ++ ", " ++ side ++ ". You'll get a link to send."


viewGames : Model -> Html Msg
viewGames model =
    div []
        [ viewServerGames model
        , viewLocalGames model
        ]


{-| Games against the computer played offline, kept in this browser.
-}
viewLocalGames : Model -> Html Msg
viewLocalGames model =
    let
        games =
            model.localGames |> List.filter (\g -> not (g.status == Over && g.result == Just "*"))
    in
    if List.isEmpty games then
        text ""

    else
        section [ class "games rise rise-3" ]
            [ div [ class "games-head" ]
                [ h2 [] [ text "On this device" ]
                , span [ class "muted" ] [ text "Played offline" ]
                ]
            , Keyed.node "div" [ class "game-grid" ] (List.indexedMap (\i g -> ( g.id, viewSummary model.pieces i g )) games)
            ]


viewServerGames : Model -> Html Msg
viewServerGames model =
    if offline model then
        -- Those need the server; this device's games are listed below.
        text ""

    else
        viewServerGamesOnline model


viewServerGamesOnline : Model -> Html Msg
viewServerGamesOnline model =
    case model.me of
        Nothing ->
            case model.loadError of
                Just e ->
                    if Api.isOffline e then
                        p [ class "muted center offline-note" ] [ text "You're offline. You can still play the computer: those games stay on this device." ]

                    else
                        p [ class "muted center" ] [ text e ]

                Nothing ->
                    text ""

        Just me ->
            if List.isEmpty me.games then
                section [ class "games rise rise-3" ]
                    [ h2 [] [ text "Your games" ]
                    , div [ class "games-empty" ] [ text "Your games will show up here. Make one above and send the link to a friend." ]
                    ]

            else
                section [ class "games rise rise-3" ]
                    [ div [ class "games-head" ]
                        [ h2 [] [ text "Your games" ]
                        , span [ class "muted" ] [ text (String.fromInt (List.length me.games) ++ " games") ]
                        ]
                    , Keyed.node "div" [ class "game-grid" ] (List.indexedMap (\i g -> ( g.id, viewSummary model.pieces i g )) me.games)
                    ]


viewSummary : String -> Int -> Api.Summary -> Html Msg
viewSummary set i g =
    let
        ( opponent, opponentLabel ) =
            if g.you == "white" then
                ( g.black, "Black" )

            else
                ( g.white, "White" )

        ( badge, badgeClass ) =
            summaryBadge g
    in
    a [ class "game-card", A.href ("/g/" ++ g.id), vars [ ( "--i", String.fromInt (min i 12) ) ] ]
        [ miniBoard set g.board (g.you == "black")
        , div [ class "game-card-body" ]
            [ div [ class "game-card-top" ]
                [ span [ class ("badge " ++ badgeClass) ] [ text badge ]
                , span [ class "muted small" ]
                    [ text
                        (case g.clock of
                            Just ( b, inc ) ->
                                tcLabel b inc

                            Nothing ->
                                "No clock"
                        )
                    ]
                ]
            , div [ class "game-card-vs" ]
                [ span [ class "muted" ] [ text "vs " ]
                , strong [] [ text (Maybe.withDefault ("Open seat (" ++ opponentLabel ++ ")") opponent) ]
                ]
            , div [ class "muted small" ]
                [ text
                    (if g.plies == 0 then
                        "No moves yet"

                     else
                        String.fromInt ((g.plies + 1) // 2) ++ " moves"
                    )
                ]
            ]
        ]


summaryBadge : Api.Summary -> ( String, String )
summaryBadge g =
    case g.status of
        Waiting ->
            ( "Waiting", "badge-wait" )

        Active ->
            if g.turn == g.you then
                ( "Your move", "badge-turn" )

            else
                ( "Their move", "badge-live" )

        Over ->
            case g.result of
                Just "1/2-1/2" ->
                    ( "Draw", "badge-draw" )

                Just "1-0" ->
                    if g.you == "white" then
                        ( "Won", "badge-won" )

                    else
                        ( "Lost", "badge-lost" )

                Just "0-1" ->
                    if g.you == "black" then
                        ( "Won", "badge-won" )

                    else
                        ( "Lost", "badge-lost" )

                _ ->
                    ( "Ended", "badge-draw" )


miniBoard : String -> String -> Bool -> Html msg
miniBoard set board flipped =
    let
        squares =
            List.range 0 63
                |> List.map
                    (\i ->
                        let
                            row =
                                i // 8

                            col =
                                modBy 8 i

                            sq =
                                if flipped then
                                    row * 8 + (7 - col)

                                else
                                    (7 - row) * 8 + col

                            light =
                                modBy 2 (Chess.fileOf sq + Chess.rankOf sq) == 1
                        in
                        div [ classList [ ( "mini-sq", True ), ( "light", light ) ] ]
                            [ case Chess.pieceAt board sq of
                                Just c ->
                                    img [ A.src (pieceSrc set (Chess.pieceFile c)), A.alt "" ] []

                                Nothing ->
                                    text ""
                            ]
                    )
    in
    div [ class "mini-board", A.attribute "aria-hidden" "true" ] squares


pencil : Html msg
pencil =
    span [ class "icon" ] [ text "✎" ]



-- PLAY


viewPlay : Model -> PlayState -> Html Msg
viewPlay model rawPlay =
    let
        p =
            withHelp model rawPlay
    in
    case p.game of
        Nothing ->
            div [ class "play loading" ]
                [ div [ class "board-col" ] [ div [ class "board-frame" ] [ div [ class "board skeleton-board" ] [] ] ]
                ]

        Just g ->
            let
                bottomBlack =
                    blackBottom p g

                ( topSide, bottomSide ) =
                    if bottomBlack then
                        ( "white", "black" )

                    else
                        ( "black", "white" )

                board =
                    shownBoard p g

                caps =
                    Chess.captures board
            in
            div [ class "play" ]
                [ div [ class "board-col" ]
                    [ playerBar model p g topSide caps
                    , div [ class "board-frame" ]
                        [ viewBoard model.pieces p g board bottomBlack
                        , viewOverlay model p g
                        , if p.connected then
                            text ""

                          else
                            div [ class "reconnecting" ] [ span [ class "spinner" ] [], text "Reconnecting…" ]
                        ]
                    , playerBar model p g bottomSide caps
                    ]
                , viewPanel model p g
                , viewChatToast model.now p
                , viewPiecesSheet model
                ]


{-| The opponent's newest chat line, dropped in from the top and faded out by
CSS. Keyed by message id so each new message replays the animation.
-}
viewChatToast : Int -> PlayState -> Html Msg
viewChatToast now p =
    case p.toast of
        Just ( m, at ) ->
            if now - at < 5000 then
                Keyed.node "div"
                    [ class "ctoast-wrap", A.attribute "aria-live" "polite" ]
                    [ ( String.fromInt m.id
                      , div [ class "ctoast" ]
                            [ span [ class ("ctoast-side side-" ++ Maybe.withDefault "none" m.side) ] []
                            , div [ class "ctoast-body" ]
                                [ div [ class "ctoast-name" ] [ text m.name ]
                                , div [ class "ctoast-text" ] [ text m.text ]
                                ]
                            ]
                      )
                    ]

            else
                text ""

        Nothing ->
            text ""


shownBoard : PlayState -> Game -> String
shownBoard p g =
    case p.viewing of
        Just n ->
            g.boards |> List.drop n |> List.head |> Maybe.withDefault ""

        Nothing ->
            liveBoard p g


vsComputer : Game -> Bool
vsComputer g =
    List.any (Maybe.map .bot >> Maybe.withDefault False) [ g.white, g.black ]


seatOf : Game -> String -> Maybe Api.Seat
seatOf g side =
    if side == "white" then
        g.white

    else
        g.black


remaining : Model -> PlayState -> Api.Clock -> String -> Int
remaining model p c side =
    let
        base =
            if side == "white" then
                c.white

            else
                c.black

        sentPending =
            p.optimistic /= Nothing
    in
    if c.running == Just side && not sentPending then
        base - max 0 (model.now - p.receivedAt)

    else
        base


playerBar : Model -> PlayState -> Game -> String -> Chess.Captures -> Html Msg
playerBar model p g side caps =
    let
        seat =
            seatOf g side

        taken =
            if side == "white" then
                caps.byWhite

            else
                caps.byBlack

        lead =
            if side == "white" then
                caps.advantage

            else
                -caps.advantage

        isTurn =
            g.status == Active && g.turn == side

        you =
            g.you == Just side
    in
    div [ classList [ ( "player-bar", True ), ( "turn", isTurn ) ] ]
        [ case seat of
            Just s ->
                div [ class "player-id" ]
                    [ span [ class "avatar-wrap" ]
                        [ if s.bot then
                            span [ class "avatar avatar-bot" ] [ img [ A.src "/assets/icon.svg", A.alt "" ] [] ]

                          else
                            avatar s.name
                        , if s.bot then
                            text ""

                          else
                            span
                                [ classList [ ( "presence", True ), ( "on", s.online ) ]
                                , A.title
                                    (if s.online then
                                        "Here now"

                                     else
                                        "Away"
                                    )
                                ]
                                []
                        ]
                    , div [ class "player-text" ]
                        [ div [ class "player-name" ]
                            [ text s.name
                            , if you then
                                span [ class "you-tag" ] [ text "you" ]

                              else if s.bot then
                                span [ class "you-tag bot-tag" ] [ text "computer" ]

                              else
                                text ""
                            , if not you && p.typingUntil > model.now then
                                span [ class "dots bar-dots", A.title "Typing a message" ] [ span [] [], span [] [], span [] [] ]

                              else
                                text ""
                            ]
                        , div [ class "captured" ]
                            (List.map (\c -> img [ class "cap", A.src (pieceSrc model.pieces (Chess.pieceFile c)), A.alt "" ] []) taken
                                ++ [ if lead > 0 then
                                        span [ class "lead" ] [ text ("+" ++ String.fromInt lead) ]

                                     else
                                        text ""
                                   ]
                            )
                        ]
                    ]

            Nothing ->
                div [ class "player-id empty" ]
                    [ span [ class "avatar avatar-empty" ] [ text "?" ]
                    , div [ class "player-text" ] [ div [ class "player-name muted" ] [ text "Open seat" ], div [ class "captured" ] [] ]
                    ]
        , if you then
            text ""

          else
            viewCallButton model g
        , case g.clock of
            Just c ->
                let
                    ms =
                        remaining model p c side

                    running =
                        c.running == Just side
                in
                div
                    [ classList
                        [ ( "clock", True )
                        , ( "running", running )
                        , ( "low", ms < 20000 && g.status == Active )
                        , ( "flagged", ms <= 0 )
                        ]
                    ]
                    [ text (Chess.formatClock ms) ]

            Nothing ->
                text ""
        ]


viewBoard : String -> PlayState -> Game -> String -> Bool -> Html Msg
viewBoard set p g board flipped =
    let
        live =
            p.viewing == Nothing

        lastMove =
            if live then
                case p.sent of
                    Just ( uci, _ ) ->
                        Maybe.map2 Tuple.pair (Chess.squareFromName (String.left 2 uci)) (Chess.squareFromName (String.slice 2 4 uci))

                    Nothing ->
                        g.lastMove |> Maybe.andThen (\( a, b ) -> Maybe.map2 Tuple.pair (Chess.squareFromName a) (Chess.squareFromName b))

            else
                p.viewing
                    |> Maybe.andThen (\n -> List.drop (n - 1) g.moves |> List.head)
                    |> Maybe.andThen
                        (\uci ->
                            if p.viewing == Just 0 then
                                Nothing

                            else
                                Maybe.map2 Tuple.pair (Chess.squareFromName (String.left 2 uci)) (Chess.squareFromName (String.slice 2 4 uci))
                        )

        shownPly =
            Maybe.withDefault (List.length g.moves) p.viewing

        hint =
            g.hint
                |> Maybe.andThen
                    (\h ->
                        if live && p.hintLevel > 0 && h.ply == List.length g.moves then
                            Just h

                        else
                            Nothing
                    )

        hintSq =
            hint |> Maybe.andThen (\h -> Chess.squareFromName (String.left 2 h.uci))

        arrows =
            List.filterMap identity
                [ p.arrow
                    |> Maybe.andThen
                        (\( ply, uci ) ->
                            if ply == shownPly then
                                Just ( uci, "arrow-show" )

                            else
                                Nothing
                        )
                , hint
                    |> Maybe.andThen
                        (\h ->
                            if p.hintLevel >= 2 then
                                Just ( h.uci, "arrow-hint" )

                            else
                                Nothing
                        )
                ]

        targets =
            case ( live, p.selected ) of
                ( True, Just sq ) ->
                    if canMove p g then
                        Chess.destinations g.legal sq

                    else
                        []

                _ ->
                    []

        -- In a coached game, the coach's grade for each square the selected
        -- piece can go to: the better moves stand out a little.
        grades =
            case ( p.selected, g.ranks ) of
                ( Just sq, Just r ) ->
                    if live && p.coachHelp && g.coached && r.ply == List.length g.moves && canMove p g then
                        Chess.grades r.moves sq

                    else
                        Dict.empty

                _ ->
                    Dict.empty

        checkSq =
            if live && p.optimistic == Nothing then
                g.check |> Maybe.andThen Chess.squareFromName

            else
                Nothing

        pos sq =
            if flipped then
                ( 7 - Chess.fileOf sq, Chess.rankOf sq )

            else
                ( Chess.fileOf sq, 7 - Chess.rankOf sq )

        hoverSq =
            p.drag
                |> Maybe.andThen
                    (\d ->
                        if d.moved then
                            toSquare flipped { x = d.x, y = d.y }

                        else
                            Nothing
                    )

        squareLayer =
            List.range 0 63
                |> List.map
                    (\i ->
                        let
                            row =
                                i // 8

                            col =
                                modBy 8 i

                            sq =
                                if flipped then
                                    row * 8 + (7 - col)

                                else
                                    (7 - row) * 8 + col

                            light =
                                modBy 2 (Chess.fileOf sq + Chess.rankOf sq) == 1

                            isLast =
                                case lastMove of
                                    Just ( a, b ) ->
                                        sq == a || sq == b

                                    Nothing ->
                                        False

                            occupied =
                                Chess.pieceAt board sq /= Nothing

                            isTarget =
                                List.member sq targets
                        in
                        div
                            [ classList
                                [ ( "sq", True )
                                , ( "light", light )
                                , ( "last", isLast )
                                , ( "selected", p.selected == Just sq && live )
                                , ( "check", checkSq == Just sq )
                                , ( "target", isTarget && not occupied )
                                , ( "target-capture", isTarget && occupied )
                                , ( "hover", hoverSq == Just sq && isTarget )
                                , ( "hint-sq", hintSq == Just sq )
                                , ( "rank-" ++ String.fromInt (Dict.get sq grades |> Maybe.withDefault 2), isTarget && Dict.member sq grades )
                                ]
                            ]
                            [ if col == 0 then
                                span [ class "coord rank" ] [ text (String.fromInt (Chess.rankOf sq + 1)) ]

                              else
                                text ""
                            , if row == 7 then
                                span [ class "coord file" ] [ text (String.fromChar (Char.fromCode (97 + Chess.fileOf sq))) ]

                              else
                                text ""
                            ]
                    )

        arriving =
            if p.animate then
                Maybe.map Tuple.second lastMove

            else
                Nothing

        fromOf =
            Maybe.map Tuple.first lastMove

        pieceLayer =
            List.range 0 63
                |> List.filterMap
                    (\sq ->
                        Chess.pieceAt board sq
                            |> Maybe.map
                                (\c ->
                                    let
                                        ( x, y ) =
                                            pos sq

                                        dragging =
                                            case p.drag of
                                                Just d ->
                                                    d.from == sq && d.moved && live

                                                Nothing ->
                                                    False

                                        arrive =
                                            arriving == Just sq

                                        ( fx, fy ) =
                                            fromOf |> Maybe.map pos |> Maybe.withDefault ( x, y )

                                        style =
                                            if dragging then
                                                case p.drag of
                                                    Just d ->
                                                        [ ( "--x", String.fromFloat (d.x * 8 - 0.5) )
                                                        , ( "--y", String.fromFloat (d.y * 8 - 0.5) )
                                                        ]

                                                    Nothing ->
                                                        []

                                            else
                                                [ ( "--x", String.fromInt x )
                                                , ( "--y", String.fromInt y )
                                                , ( "--fx", String.fromInt fx )
                                                , ( "--fy", String.fromInt fy )
                                                ]

                                        key =
                                            if arrive then
                                                "a" ++ String.fromInt (List.length g.moves) ++ "-" ++ String.fromInt sq

                                            else
                                                String.fromInt sq
                                    in
                                    ( key
                                    , div
                                        [ classList
                                            [ ( "piece", True )
                                            , ( "dragging", dragging )
                                            , ( "arrive", arrive )
                                            , ( "movable", live && canMove p g && Just (Chess.pieceColor c) == g.you )
                                            ]
                                        , vars (( "background-image", "url(" ++ pieceSrc set (Chess.pieceFile c) ++ ")" ) :: style)
                                        ]
                                        []
                                    )
                                )
                    )
    in
    div
        [ A.id "board"
        , classList [ ( "board", True ), ( "interactive", canMove p g ), ( "past", not live ) ]
        , E.custom "pointerdown" (pointDecoder PointerDown True)
        , E.on "pointermove" (pointDecoder PointerMove False |> D.map .message)
        , E.on "pointerup" (pointDecoder PointerUp False |> D.map .message)
        , E.on "pointercancel" (pointDecoder PointerUp False |> D.map .message)
        , E.preventDefaultOn "contextmenu" (D.succeed ( CancelPromotion, True ))
        ]
        [ div [ class "squares" ] squareLayer
        , Keyed.node "div" [ class "pieces" ] pieceLayer
        , viewArrows pos arrows
        , case p.promotion of
            Just ( _, to ) ->
                viewPromotion set g to flipped

            Nothing ->
                text ""
        ]


{-| Coach arrows (a better move, their answer, a hint) over the board, in
board units: one square is 1.
-}
viewArrows : (Int -> ( Int, Int )) -> List ( String, String ) -> Html msg
viewArrows pos arrows =
    let
        one ( uci, kind ) =
            case ( Chess.squareFromName (String.left 2 uci), Chess.squareFromName (String.slice 2 4 uci) ) of
                ( Just a, Just b ) ->
                    let
                        ( ax, ay ) =
                            pos a

                        ( bx, by ) =
                            pos b

                        ( x1, y1 ) =
                            ( toFloat ax + 0.5, toFloat ay + 0.5 )

                        ( x2, y2 ) =
                            ( toFloat bx + 0.5, toFloat by + 0.5 )

                        len =
                            sqrt ((x2 - x1) ^ 2 + (y2 - y1) ^ 2)

                        ( ux, uy ) =
                            ( (x2 - x1) / len, (y2 - y1) / len )

                        -- The line stops where the head starts.
                        ( ex, ey ) =
                            ( x2 - ux * 0.32, y2 - uy * 0.32 )

                        head =
                            [ ( x2 - ux * 0.08, y2 - uy * 0.08 )
                            , ( ex - uy * 0.22, ey + ux * 0.22 )
                            , ( ex + uy * 0.22, ey - ux * 0.22 )
                            ]
                                |> List.map (\( x, y ) -> String.fromFloat x ++ "," ++ String.fromFloat y)
                                |> String.join " "
                    in
                    Just
                        (Svg.g [ SA.class kind ]
                            [ Svg.line
                                [ SA.x1 (String.fromFloat x1)
                                , SA.y1 (String.fromFloat y1)
                                , SA.x2 (String.fromFloat ex)
                                , SA.y2 (String.fromFloat ey)
                                , SA.strokeWidth "0.17"
                                , SA.strokeLinecap "round"
                                ]
                                []
                            , Svg.polygon [ SA.points head, SA.stroke "none" ] []
                            ]
                        )

                _ ->
                    Nothing
    in
    if List.isEmpty arrows then
        text ""

    else
        Svg.svg [ SA.class "arrows", SA.viewBox "0 0 8 8" ] (List.filterMap one arrows)


pointDecoder : (Point -> Msg) -> Bool -> D.Decoder { message : Msg, stopPropagation : Bool, preventDefault : Bool }
pointDecoder toMsg prevent =
    D.map2 Point (D.field "cheeseX" D.float) (D.field "cheeseY" D.float)
        |> D.map (\pt -> { message = toMsg pt, stopPropagation = False, preventDefault = prevent })


viewPromotion : String -> Game -> Int -> Bool -> Html Msg
viewPromotion set g to flipped =
    let
        color =
            if g.you == Just "black" then
                "b"

            else
                "w"

        col =
            if flipped then
                7 - Chess.fileOf to

            else
                Chess.fileOf to
    in
    div [ class "promo-scrim", E.stopPropagationOn "pointerdown" (D.succeed ( CancelPromotion, True )) ]
        [ div [ class "promo", vars [ ( "--col", String.fromInt col ) ] ]
            ([ ( 'q', "Q" ), ( 'n', "N" ), ( 'r', "R" ), ( 'b', "B" ) ]
                |> List.map
                    (\( c, l ) ->
                        button
                            [ class "promo-btn"
                            , E.stopPropagationOn "pointerdown" (D.succeed ( Promote c, True ))
                            , A.attribute "aria-label" ("Promote to " ++ l)
                            ]
                            [ img [ A.src (pieceSrc set (color ++ l)), A.alt "" ] [] ]
                    )
            )
        ]


{-| By your opponent's name: call them, or join them if they're waiting. The
call has its own buttons once you're in it.
-}
viewCallButton : Model -> Game -> Html Msg
viewCallButton model g =
    case ( model.calls && g.you /= Nothing, g.call ) of
        ( True, Just c ) ->
            let
                on =
                    not (List.isEmpty c.others)
            in
            if model.call == Just c.id then
                text ""

            else
                button
                    [ classList [ ( "call-btn", True ), ( "ringing", c.them ) ]
                    , E.onClick (StartCall c.id)
                    , A.attribute "aria-label"
                        (if on then
                            "Join the video call with " ++ nameList (List.length c.others) c.others

                         else
                            "Video call " ++ theirName g
                        )
                    , A.title "Video call"
                    ]
                    [ span [ class "call-icon" ] []
                    , if on then
                        text "Join"

                      else
                        text ""
                    ]

        _ ->
            text ""


viewOverlay : Model -> PlayState -> Game -> Html Msg
viewOverlay model ps g =
    case g.status of
        Waiting ->
            if g.you /= Nothing && g.invited /= Nothing then
                let
                    friend =
                        g.invited |> Maybe.map Tuple.first |> Maybe.withDefault "your friend"
                in
                overlayCard "invite"
                    [ h2 [] [ text ("Waiting for " ++ friend) ]
                    , p [ class "muted" ] [ text "Your invite is on their screen. The game starts when they say yes. Stay here: it goes away if you leave." ]
                    , div [ class "waiting-line" ] [ span [ class "dots" ] [ span [] [], span [] [], span [] [] ], text "Asking them now" ]
                    , button [ class "btn btn-ghost", E.onClick (Send "abort") ] [ text "Cancel" ]
                    ]

            else if g.you /= Nothing then
                overlayCard "invite"
                    [ h2 [] [ text "Invite a friend" ]
                    , p [ class "muted" ] [ text "Send them this link. The game starts as soon as they open it." ]
                    , div [ class "link-box" ]
                        [ input [ A.readonly True, A.value (gameUrl model), A.id "share-link", E.on "focus" (D.succeed Copy) ] []
                        , button [ class "btn btn-primary", E.onClick Copy ]
                            [ text
                                (if ps.copied then
                                    "Copied ✓"

                                 else
                                    "Copy"
                                )
                            ]
                        ]
                    , div [ class "invite-actions" ]
                        [ button [ class "btn btn-ghost", E.onClick Share ] [ text "Share…" ]
                        , button [ class "btn btn-ghost", E.onClick (Send "abort") ] [ text "Cancel game" ]
                        ]
                    , div [ class "waiting-line" ] [ span [ class "dots" ] [ span [] [], span [] [], span [] [] ], text "Waiting for your opponent" ]
                    ]

            else
                let
                    host =
                        case ( g.white, g.black ) of
                            ( Just w, _ ) ->
                                w.name

                            ( _, Just b ) ->
                                b.name

                            _ ->
                                "Someone"

                    yourSide =
                        if g.white == Nothing then
                            "White"

                        else
                            "Black"
                in
                overlayCard "join"
                    [ p [ class "eyebrow" ] [ text "You're invited" ]
                    , h2 [] [ text (host ++ " wants to play") ]
                    , div [ class "join-meta" ]
                        [ span [ class "chip" ] [ text (Maybe.map (\c -> tcLabel c.base c.inc) g.clock |> Maybe.withDefault "No clock") ]
                        , span [ class "chip" ] [ text ("You play " ++ yourSide) ]
                        ]
                    , Html.form [ class "join-form", E.onSubmit Join ]
                        [ label [ A.for "join-name" ] [ text "Your name" ]
                        , input [ A.id "join-name", A.value ps.joinName, E.onInput JoinNameInput, A.maxlength 24, A.placeholder "Pick a name" ] []
                        , button [ class "btn btn-primary btn-big", A.type_ "submit", A.disabled ps.joining ]
                            [ text
                                (if ps.joining then
                                    "Joining…"

                                 else
                                    "Play"
                                )
                            ]
                        ]
                    ]

        Over ->
            if ps.overlayClosed then
                text ""

            else
                let
                    ( headline, tone ) =
                        resultHeadline g
                in
                overlayCard ("result " ++ tone)
                    [ button [ class "close", E.onClick CloseOverlay, A.attribute "aria-label" "Close" ] [ text "×" ]
                    , div [ class "result-score" ] [ text (scoreText g) ]
                    , h2 [] [ text headline ]
                    , p [ class "muted" ] [ text (reasonText g) ]
                    , resultActions g
                    ]

        Active ->
            text ""


resultActions : Game -> Html Msg
resultActions g =
    div [ class "result-actions" ]
        [ if g.you /= Nothing && g.result /= Just "*" then
            case ( g.rematchOffer, g.you ) of
                ( Just offered, Just me ) ->
                    if offered == me then
                        button [ class "btn btn-ghost", A.disabled True ] [ text "Rematch offered…" ]

                    else
                        button [ class "btn btn-primary pulse", E.onClick (Send "rematch") ] [ text "Accept rematch" ]

                _ ->
                    button [ class "btn btn-primary", E.onClick (Send "rematch") ] [ text "Rematch" ]

          else
            text ""
        , a [ class "btn btn-ghost", A.href "/" ] [ text "New game" ]
        ]


overlayCard : String -> List (Html Msg) -> Html Msg
overlayCard kind body =
    div [ class "overlay" ] [ div [ class ("overlay-card pop " ++ kind) ] body ]


winner : Game -> Maybe String
winner g =
    case g.result of
        Just "1-0" ->
            Just "white"

        Just "0-1" ->
            Just "black"

        _ ->
            Nothing


scoreText : Game -> String
scoreText g =
    case g.result of
        Just "1/2-1/2" ->
            "½ – ½"

        Just "1-0" ->
            "1 – 0"

        Just "0-1" ->
            "0 – 1"

        _ ->
            "–"


resultHeadline : Game -> ( String, String )
resultHeadline g =
    if g.result == Just "*" then
        case g.invited of
            Just ( friend, True ) ->
                ( friend ++ " can't play now", "neutral" )

            _ ->
                ( "Game aborted", "neutral" )

    else
        case ( winner g, g.you ) of
            ( Nothing, _ ) ->
                ( "Draw", "neutral" )

            ( Just w, Just me ) ->
                if w == me then
                    ( "You won!", "win" )

                else
                    ( "You lost", "loss" )

            ( Just w, Nothing ) ->
                ( seatName (seatOf g w) (capitalize w) ++ " won", "neutral" )


capitalize : String -> String
capitalize s =
    String.toUpper (String.left 1 s) ++ String.dropLeft 1 s


reasonText : Game -> String
reasonText g =
    case g.reason of
        Just "checkmate" ->
            "by checkmate"

        Just "timeout" ->
            "on time"

        Just "resignation" ->
            "by resignation"

        Just "agreement" ->
            "by agreement"

        Just "stalemate" ->
            "by stalemate"

        Just "repetition" ->
            "by threefold repetition"

        Just "insufficient material" ->
            "by insufficient material"

        Just "fifty-move rule" ->
            "by the fifty-move rule"

        Just "timeout vs insufficient material" ->
            "time ran out, but there was no way to mate"

        Just "aborted" ->
            if Maybe.map Tuple.second g.invited == Just True then
                "They said not now. Try again later."

            else
                "Nobody played a move, so it doesn't count."

        Just r ->
            r

        Nothing ->
            ""


statusLine : PlayState -> Game -> ( String, String )
statusLine p g =
    case g.status of
        Waiting ->
            ( "Waiting for an opponent", "wait" )

        Over ->
            ( if g.result == Just "*" then
                "Game aborted"

              else
                String.replace "!" "" (Tuple.first (resultHeadline g)) ++ " " ++ reasonText g
            , "over"
            )

        Active ->
            if p.viewing /= Nothing then
                ( "Looking back at move " ++ String.fromInt ((Maybe.withDefault 0 p.viewing + 1) // 2), "past" )

            else if g.you == Just g.turn then
                ( if g.check /= Nothing then
                    "Check! Your move"

                  else
                    "Your move"
                , "you"
                )

            else if g.you == Nothing then
                ( capitalize g.turn ++ " to move", "watch" )

            else if Maybe.map .bot (seatOf g g.turn) == Just True then
                ( seatName (seatOf g g.turn) "The computer" ++ " is thinking", "them" )

            else
                ( "Waiting for " ++ seatName (seatOf g g.turn) "them", "them" )


viewPanel : Model -> PlayState -> Game -> Html Msg
viewPanel model p g =
    let
        now =
            model.now

        ( line, tone ) =
            statusLine p g
    in
    aside
        [ classList
            [ ( "panel", True )
            , ( "moves-closed", not model.prefs.moves )
            , ( "chat-closed", not model.prefs.chat || not (hasChat g) )
            ]
        ]
        [ div [ class "panel-head" ]
            [ div [ class ("status status-" ++ tone) ] [ span [ class "status-dot" ] [], text line ]
            , div [ class "panel-meta" ]
                [ span [ class "chip" ] [ text (Maybe.map (\c -> tcLabel c.base c.inc) g.clock |> Maybe.withDefault "No clock") ]
                , if g.you == Nothing && g.status /= Waiting then
                    span [ class "chip chip-watch" ] [ text "Watching" ]

                  else
                    text ""
                , case g.friend of
                    Just "none" ->
                        button [ class "chip chip-add", E.onClick (AddFriend g.id) ] [ text "+ Add friend" ]

                    Just "incoming" ->
                        button [ class "chip chip-add", E.onClick (AddFriend g.id) ] [ text "Accept friend" ]

                    Just "outgoing" ->
                        span [ class "chip" ] [ text "Asked to be friends" ]

                    _ ->
                        text ""
                , if g.coach then
                    span [ class "chip chip-coach" ] [ text "Coached" ]

                  else
                    text ""
                , if g.status == Active && not (String.startsWith "local-" g.id) then
                    button [ class "chip chip-add", E.onClick Copy, A.title "Anyone with the link can watch, chat and join the video call" ]
                        [ text
                            (if p.copied then
                                "Link copied ✓"

                             else
                                "Copy watch link"
                            )
                        ]

                  else
                    text ""
                ]
            , viewWatchers g
            , viewWatchCall model g
            ]
        , viewDrawOffer g
        , if g.coached then
            viewCoach p g

          else
            text ""
        , section [ class "fold fold-moves" ]
            [ foldHead "Moves" "moves" model.prefs.moves ToggleMoves (List.head (List.reverse g.sans) |> Maybe.map (\san -> span [ class "fold-note" ] [ text san ]))
            , if model.prefs.moves then
                viewMoves p g

              else
                text ""
            ]
        , div [ class "nav-row" ]
            [ navBtn "⏮" "First move" (ViewPly (Just 0)) (List.isEmpty g.moves || p.viewing == Just 0)
            , navBtn "‹" "Previous move" (Step -1) (List.isEmpty g.moves || p.viewing == Just 0)
            , navBtn "›" "Next move" (Step 1) (p.viewing == Nothing)
            , navBtn "⏭" "Latest move" (ViewPly Nothing) (p.viewing == Nothing)
            , navBtn "⇅" "Flip board" Flip False
            , navBtn "♞" "Change pieces" TogglePieces False
            ]
        , viewActions p g
        , viewChat model.prefs.chat now p g
        ]


{-| Who else is here to watch.
-}
viewWatchers : Game -> Html Msg
viewWatchers g =
    if g.watchers.count == 0 then
        text ""

    else
        div [ class "watchers" ]
            [ span [ class "watch-icon", A.attribute "aria-hidden" "true" ] []
            , span []
                [ text
                    (nameList g.watchers.count g.watchers.names
                        ++ (if g.you == Nothing then
                                " also watching"

                            else if g.watchers.count == 1 then
                                " is watching"

                            else
                                " are watching"
                           )
                    )
                ]
            ]


{-| Watching, and the players are on video: join them.
-}
viewWatchCall : Model -> Game -> Html Msg
viewWatchCall model g =
    case ( model.calls && g.you == Nothing, g.call ) of
        ( True, Just c ) ->
            if c.them && model.call /= Just c.id then
                button [ class "btn btn-primary watch-call", E.onClick (StartCall c.id) ]
                    [ span [ class "call-icon" ] [], text ("Join " ++ nameList (List.length c.others) c.others ++ " on video") ]

            else
                text ""

        _ ->
            text ""


{-| "Ann", "Ann and Bo", "Ann, Bo and 3 others", from a count and the first
few names.
-}
nameList : Int -> List String -> String
nameList count names =
    let
        shown =
            if count <= 3 then
                List.take 3 names

            else
                List.take 2 names

        rest =
            count - List.length shown
    in
    if rest > 0 then
        String.join ", " shown
            ++ " and "
            ++ String.fromInt rest
            ++ (if rest == 1 then
                    " other"

                else
                    " others"
               )

    else
        case List.reverse shown of
            last :: first :: more ->
                String.join ", " (List.reverse (first :: more)) ++ " and " ++ last

            _ ->
                String.concat shown


{-| A panel's title, which opens and closes it. `note` shows while closed.
-}
foldHead : String -> String -> Bool -> Msg -> Maybe (Html Msg) -> Html Msg
foldHead title id open msg note =
    button
        ([ classList [ ( "fold-head", True ), ( "open", open ) ]
         , E.onClick msg
         , A.attribute "aria-expanded"
            (if open then
                "true"

             else
                "false"
            )
         ]
            ++ (if open then
                    [ A.attribute "aria-controls" id ]

                else
                    []
               )
        )
        [ span [ class "fold-title" ] [ text title ]
        , if open then
            text ""

          else
            Maybe.withDefault (text "") note
        , span [ class "fold-arrow", A.attribute "aria-hidden" "true" ] []
        ]


hasChat : Game -> Bool
hasChat g =
    if g.you == Nothing then
        g.status /= Waiting

    else
        -- The computer doesn't talk, but people watching might.
        not (vsComputer g) || g.watchers.count > 0 || not (List.isEmpty g.chat)


viewChat : Bool -> Int -> PlayState -> Game -> Html Msg
viewChat open now p g =
    let
        unread =
            List.drop p.chatSeen g.chat |> List.filter (not << .mine) |> List.length
    in
    if not (hasChat g) then
        text ""

    else if not open then
        section [ class "chat" ]
            [ foldHead "Chat" "chat-log" False ToggleChat <|
                if unread > 0 then
                    Just (span [ class "fold-new" ] [ text (String.fromInt unread ++ " new") ])

                else
                    Nothing
            ]

    else
        section [ class "chat" ]
            [ foldHead "Chat" "chat-log" True ToggleChat Nothing
            , Keyed.node "div"
                [ class "chat-log", A.id "chat-log", A.attribute "aria-live" "polite" ]
                ((if List.isEmpty g.chat && p.typingUntil <= now then
                    [ ( "empty", div [ class "chat-empty" ] [ text
                                (if g.you == Nothing then
                                    "Say hi to the players"

                                 else if vsComputer g then
                                    "Say hi to whoever's watching"

                                 else
                                    "Say hi to your opponent"
                                )
                            ] ) ]

                  else
                    List.map
                        (\m ->
                            ( String.fromInt m.id
                            , div [ classList [ ( "msg", True ), ( "mine", m.mine ) ] ]
                                [ if m.mine then
                                    text ""

                                  else
                                    span [ class "msg-name" ]
                                        [ text
                                            (if m.side == Nothing then
                                                m.name ++ " · watching"

                                             else
                                                m.name
                                            )
                                        ]
                                , span [ class "msg-text" ] [ text m.text ]
                                ]
                            )
                        )
                        g.chat
                 )
                    ++ (if p.typingUntil > now then
                            [ ( "typing"
                              , div [ class "msg typing", A.attribute "aria-label" "typing" ]
                                    [ span [ class "dots" ] [ span [] [], span [] [], span [] [] ] ]
                              )
                            ]

                        else
                            []
                       )
                )
            , Html.form [ class "chat-form", E.onSubmit SendChat ]
                [ input
                    [ A.value p.chatDraft
                    , E.onInput ChatInput
                    , A.placeholder "Message"
                    , A.maxlength 300
                    , A.attribute "aria-label" "Chat message"
                    , A.attribute "enterkeyhint" "send"
                    , A.attribute "autocomplete" "off"
                    ]
                    []
                , button [ class "chat-send", A.type_ "submit", A.disabled (String.trim p.chatDraft == ""), A.attribute "aria-label" "Send" ] [ text "↑" ]
                ]
            ]


navBtn : String -> String -> Msg -> Bool -> Html Msg
navBtn icon label msg disabled =
    button [ class "nav-btn", E.onClick msg, A.disabled disabled, A.title label, A.attribute "aria-label" label ] [ text icon ]


viewDrawOffer : Game -> Html Msg
viewDrawOffer g =
    case ( g.drawOffer, g.you, g.status ) of
        ( Just by, Just me, Active ) ->
            if by /= me then
                div [ class "offer pop" ]
                    [ span [] [ strong [] [ text (seatName (seatOf g by) "Your opponent") ], text " offers a draw" ]
                    , div [ class "offer-actions" ]
                        [ button [ class "btn btn-small btn-primary", E.onClick (Send "offerDraw") ] [ text "Accept" ]
                        , button [ class "btn btn-small btn-ghost", E.onClick (Send "declineDraw") ] [ text "Decline" ]
                        ]
                    ]

            else
                div [ class "offer subtle" ] [ text "You offered a draw" ]

        _ ->
            text ""


viewMoves : PlayState -> Game -> Html Msg
viewMoves p g =
    let
        current =
            Maybe.withDefault (List.length g.sans) p.viewing

        pairs =
            pairUp 1 g.sans

        cell ply san =
            let
                mark =
                    noteAt g ply |> Maybe.map .verdict
            in
            button
                [ classList [ ( "mv", True ), ( "on", ply == current ) ]
                , E.onClick (ViewPly (Just ply))
                ]
                [ text san
                , case mark of
                    Just v ->
                        span [ class ("mv-mark v-" ++ v), A.title (Tuple.second (verdictInfo v)) ] [ text (Tuple.first (verdictInfo v)) ]

                    Nothing ->
                        text ""
                ]
    in
    div [ class "moves", A.id "moves" ]
        (if List.isEmpty g.sans then
            [ div [ class "moves-empty" ]
                [ text
                    (if g.status == Active then
                        "White plays first. Moves show up here."

                     else
                        "No moves yet."
                    )
                ]
            ]

         else
            List.map
                (\( n, w, b ) ->
                    div [ class "move-row" ]
                        [ span [ class "move-no" ] [ text (String.fromInt n ++ ".") ]
                        , cell (n * 2 - 1) w
                        , case b of
                            Just s ->
                                cell (n * 2) s

                            Nothing ->
                                span [] []
                        ]
                )
                pairs
                ++ [ div [ class "moves-end", A.id "moves-end" ] [] ]
        )



-- COACH


noteAt : Game -> Int -> Maybe Api.Note
noteAt g ply =
    g.notes |> List.filter (\n -> n.ply == ply) |> List.head


{-| A verdict's mark and name.
-}
verdictInfo : String -> ( String, String )
verdictInfo v =
    case v of
        "great" ->
            ( "!", "Great find" )

        "best" ->
            ( "★", "Best move" )

        "good" ->
            ( "✓", "Good" )

        "inaccuracy" ->
            ( "?!", "Inaccuracy" )

        "mistake" ->
            ( "?", "Mistake" )

        "blunder" ->
            ( "??", "Blunder" )

        _ ->
            ( "□", "Only move" )


{-| Whether ply `n` (1 = white's first move) was played by `side`.
-}
plyBy : Maybe String -> Int -> Bool
plyBy side n =
    n >= 1 && (modBy 2 n == 1) == (side == Just "white")


moveLabel : Game -> Int -> String
moveLabel g ply =
    let
        san =
            g.sans |> List.drop (ply - 1) |> List.head |> Maybe.withDefault ""

        no =
            String.fromInt ((ply + 1) // 2)
    in
    if modBy 2 ply == 1 then
        no ++ ". " ++ san

    else
        no ++ "… " ++ san


{-| The coach's score, from your side: "+1.4", "−0.3", "Mate in 2".
-}
evalText : Maybe String -> Api.Note -> String
evalText you n =
    let
        sign =
            if you == Just "black" then
                -1

            else
                1
    in
    case n.mate of
        Just m ->
            if m * sign > 0 then
                "You mate in " ++ String.fromInt (abs m)

            else
                "Mated in " ++ String.fromInt (abs m)

        Nothing ->
            let
                v =
                    toFloat (n.eval * sign) / 100

                r =
                    toFloat (round (v * 10)) / 10
            in
            if abs r < 0.2 then
                "Even"

            else if r > 0 then
                "+" ++ String.fromFloat r

            else
                "−" ++ String.fromFloat (abs r)


canTakeBack : Game -> Bool
canTakeBack g =
    let
        mine =
            List.range 1 (List.length g.moves) |> List.any (plyBy g.you)
    in
    mine
        && (case g.status of
                Active ->
                    True

                Over ->
                    g.rematchId == Nothing && not (List.member g.reason [ Just "resignation", Just "aborted", Just "timeout" ])

                Waiting ->
                    False
           )


viewCoach : PlayState -> Game -> Html Msg
viewCoach ps g =
    let
        len =
            List.length g.moves

        live =
            ps.viewing == Nothing

        shown =
            Maybe.withDefault len ps.viewing

        lastMine =
            List.range 1 shown |> List.reverse |> List.filter (plyBy g.you) |> List.head

        note =
            lastMine |> Maybe.andThen (noteAt g)

        yourTurn =
            g.status == Active && g.you == Just g.turn

        hint =
            g.hint
                |> Maybe.andThen
                    (\h ->
                        if h.ply == len then
                            Just h

                        else
                            Nothing
                    )

        showingHint =
            live && ps.hintLevel > 0 && yourTurn

        pending =
            live && lastMine /= Nothing && note == Nothing

        evalChip =
            case note of
                Just n ->
                    span [ class "coach-eval" ] [ text (evalText g.you n) ]

                Nothing ->
                    text ""

        hintBody =
            case hint of
                Just h ->
                    div [ class "coach-note coach-hint", A.attribute "aria-live" "polite" ]
                        [ div [ class "coach-line" ] [ span [ class "verdict v-hint" ] [ text "💡" ], span [ class "coach-move" ] [ text "Hint" ] ]
                        , p [ class "coach-text" ] [ text h.nudge ]
                        , if ps.hintLevel >= 2 then
                            p [ class "coach-text coach-reveal" ] [ text "Best move: ", strong [] [ text h.san ] ]

                          else
                            text ""
                        ]

                Nothing ->
                    div [ class "coach-note coach-thinking" ] [ span [ class "spinner" ] [], text "Thinking about your position…" ]

        noteBody =
            case ( note, lastMine ) of
                ( Just n, Just ply ) ->
                    let
                        ( mark, label ) =
                            verdictInfo n.verdict
                    in
                    div [ class ("coach-note v-" ++ n.verdict), A.attribute "aria-live" "polite" ]
                        [ div [ class "coach-line" ]
                            [ span [ class ("verdict v-" ++ n.verdict) ] [ text mark ]
                            , span [ class "coach-move" ] [ text (moveLabel g ply) ]
                            , span [ class "coach-label" ] [ text label ]
                            ]
                        , p [ class "coach-text" ] [ text n.text ]
                        , if n.best /= Nothing || n.reply /= Nothing then
                            div [ class "coach-links" ]
                                [ case n.reply of
                                    Just ( san, uci ) ->
                                        button [ class "coach-link link-reply", E.onClick (ShowArrow ply uci) ] [ text ("See " ++ san) ]

                                    Nothing ->
                                        text ""
                                , case n.best of
                                    Just ( san, uci ) ->
                                        button [ class "coach-link link-best", E.onClick (ShowArrow (ply - 1) uci) ] [ text ("Show " ++ san) ]

                                    Nothing ->
                                        text ""
                                ]

                          else
                            text ""
                        ]

                ( Nothing, Just _ ) ->
                    if pending then
                        div [ class "coach-note coach-thinking" ] [ span [ class "spinner" ] [], text "Looking at your move…" ]

                    else
                        div [ class "coach-note coach-empty" ] [ text "No note on this move." ]

                _ ->
                    div [ class "coach-note coach-empty" ]
                        [ text
                            (if ps.coachHelp then
                                "I'll show you the best move on your turn, and tell you how each move went."

                             else
                                "I'll look at every move you make and tell you how it went. Stuck? Ask for a hint."
                            )
                        ]

        body =
            if showingHint && ps.coachHelp then
                if lastMine == Nothing then
                    hintBody

                else
                    div [ class "coach-stack" ] [ noteBody, hintBody ]

            else if showingHint then
                hintBody

            else
                noteBody

        counts =
            [ "great", "best", "good", "inaccuracy", "mistake", "blunder" ]
                |> List.filterMap
                    (\v ->
                        case List.length (List.filter (\n -> n.verdict == v) g.notes) of
                            0 ->
                                Nothing

                            k ->
                                Just (span [ class ("tally v-" ++ v) ] [ span [ class "tally-mark" ] [ text (Tuple.first (verdictInfo v)) ], text (String.fromInt k ++ " " ++ String.toLower (Tuple.second (verdictInfo v))) ])
                    )
    in
    section [ class "coach" ]
        [ div [ class "coach-head" ]
            [ span [ class "coach-title" ] [ text "Coach" ]
            , evalChip
            , button
                [ classList [ ( "help-toggle", True ), ( "on", ps.coachHelp ) ]
                , E.onClick ToggleCoachHelp
                , A.attribute "role" "switch"
                , A.attribute "aria-checked"
                    (if ps.coachHelp then
                        "true"

                     else
                        "false"
                    )
                , A.title "Show the best move and rank your options on every turn"
                ]
                [ span [ class "help-toggle-label" ] [ text "Show moves" ], span [ class "switch" ] [ span [] [] ] ]
            ]
        , body
        , if g.status == Over && not (List.isEmpty counts) then
            div [ class "tallies" ] counts

          else
            text ""
        , div [ class "coach-actions" ]
            [ if ps.coachHelp then
                text ""

              else
                button
                    [ class "btn btn-ghost btn-small"
                    , E.onClick AskHint
                    , A.disabled (not yourTurn || (showingHint && ps.hintLevel >= 2))
                    ]
                    [ text
                        (if showingHint && ps.hintLevel == 1 then
                            "Show the move"

                         else
                            "Hint"
                        )
                    ]
            , button [ class "btn btn-ghost btn-small", E.onClick TakeBack, A.disabled (not (canTakeBack g)) ] [ text "Take back" ]
            ]
        ]


pairUp : Int -> List String -> List ( Int, String, Maybe String )
pairUp n sans =
    case sans of
        w :: b :: rest ->
            ( n, w, Just b ) :: pairUp (n + 1) rest

        [ w ] ->
            [ ( n, w, Nothing ) ]

        [] ->
            []


viewActions : PlayState -> Game -> Html Msg
viewActions p g =
    case ( g.status, g.you ) of
        ( Active, Just me ) ->
            div [ class "actions" ]
                [ if List.length g.moves < 2 then
                    button [ class "btn btn-ghost", E.onClick (Send "abort") ] [ text "Abort" ]

                  else
                    button [ classList [ ( "btn", True ), ( "btn-ghost", not p.confirmResign ), ( "btn-danger", p.confirmResign ) ], E.onClick Resign ]
                        [ text
                            (if p.confirmResign then
                                "Really resign?"

                             else
                                "Resign"
                            )
                        ]
                , button [ class "btn btn-ghost", E.onClick (Send "offerDraw"), A.disabled (g.drawOffer == Just me || List.length g.moves < 2) ]
                    [ text
                        (if g.drawOffer /= Nothing && g.drawOffer /= Just me then
                            "Accept draw"

                         else
                            "Offer draw"
                        )
                    ]
                ]

        ( Over, _ ) ->
            if p.overlayClosed then
                div [ class "actions" ] [ resultActions g ]

            else
                text ""

        ( Waiting, Just _ ) ->
            if g.invited /= Nothing then
                text ""

            else
                div [ class "actions" ]
                    [ button [ class "btn btn-primary", E.onClick Copy ]
                        [ text
                            (if p.copied then
                                "Link copied ✓"

                             else
                                "Copy invite link"
                            )
                        ]
                    ]

        _ ->
            text ""



-- LEADERBOARD


viewLeaderboard : Model -> Html Msg
viewLeaderboard model =
    let
        me =
            Maybe.map .player model.me

        row i s =
            li [ classList [ ( "score", True ), ( "you", Maybe.map .id me == Just s.id ) ] ]
                [ span [ classList [ ( "score-rank", True ), ( "first", i == 0 ) ] ] [ text (String.fromInt (i + 1)) ]
                , avatar s.name
                , div [ class "friend-text" ]
                    [ strong [] [ text s.name ]
                    , span [ class "muted small" ] [ text (wonLost s) ]
                    ]
                , strong [ class "score-pct" ] [ text (winPercent s) ]
                ]
    in
    div [ class "leaderboard rise" ]
        [ div []
            [ h1 [] [ text "Leaderboard" ]
            , p [ class "muted" ] [ text "Wins out of wins and losses against other people. Draws and games against the computer don't count." ]
            ]
        , case model.leaderboard of
            Nothing ->
                text ""

            Just (Err e) ->
                p [ class "form-error" ] [ text e ]

            Just (Ok board) ->
                if List.isEmpty board.players then
                    div [ class "games-empty" ] [ text "Nobody's on the board yet. Claim your name and win a game against a friend to be the first." ]

                else
                    ol [ class "scores" ] (List.indexedMap row board.players)
        , case me of
            Just player ->
                if player.claimed then
                    text ""

                else
                    p [ class "muted" ] [ a [ class "friend-watch", A.href "/account" ] [ text "Claim your name" ], text " to be on the leaderboard. The games you've already played count." ]

            Nothing ->
                text ""
        ]


{-| Your win percentage, beside your name on the account page.
-}
viewMyScore : Model -> Html Msg
viewMyScore model =
    case model.leaderboard of
        Just (Ok board) ->
            a [ class "my-score", A.href "/leaderboard", A.title "See the leaderboard" ]
                (case board.you of
                    Just s ->
                        [ strong [ class "score-pct" ] [ text (winPercent s) ]
                        , span [ class "muted small" ] [ text (wonLost s) ]
                        ]

                    Nothing ->
                        [ strong [ class "score-pct" ] [ text "–" ]
                        , span [ class "muted small" ] [ text "No wins or losses" ]
                        ]
                )

        _ ->
            text ""


winPercent : Api.Score -> String
winPercent s =
    String.fromInt (round (100 * toFloat s.wins / toFloat (max 1 s.games))) ++ "%"


wonLost : Api.Score -> String
wonLost s =
    String.fromInt s.wins ++ " won, " ++ String.fromInt (s.games - s.wins) ++ " lost"


trophy : Html msg
trophy =
    Svg.svg [ SA.viewBox "0 0 24 24", SA.width "18", SA.height "18", SA.fill "none", SA.stroke "currentColor", SA.strokeWidth "2", SA.strokeLinecap "round", SA.strokeLinejoin "round" ]
        [ Svg.path [ SA.d "M7 4h10v6a5 5 0 0 1-10 0zM7 6H4v1a3 3 0 0 0 3 3M17 6h3v1a3 3 0 0 1-3 3M12 15v4M8 20h8" ] [] ]



-- ACCOUNT


viewAccount : Model -> Html Msg
viewAccount model =
    case model.me of
        Nothing ->
            div [ class "account" ] []

        Just me ->
            let
                a =
                    model.account
            in
            div [ class "account rise" ]
                [ section [ class "card account-card" ]
                    [ div [ class "account-head" ]
                        [ avatar me.player.name
                        , div []
                            [ h1 [] [ text me.player.name ]
                            , p [ class "muted" ]
                                [ text
                                    (if me.player.claimed then
                                        "Your claimed name"

                                     else
                                        "Guest in this browser · " ++ String.fromInt (List.length me.games) ++ " games"
                                    )
                                ]
                            ]
                        , viewMyScore model
                        ]
                    , if model.editingName then
                        Html.form [ class "inline-form", E.onSubmit SaveName ]
                            [ input [ A.value model.nameDraft, E.onInput NameInput, A.maxlength 24, A.attribute "aria-label" "Your name" ] []
                            , button [ class "btn btn-primary btn-small", A.type_ "submit" ] [ text "Save" ]
                            ]

                      else
                        button [ class "btn btn-ghost btn-small", E.onClick EditName ] [ pencil, text " Change name" ]
                    ]
                , case a.done of
                    Just d ->
                        section [ class "card done pop" ] [ h2 [] [ text "All set" ], p [] [ text d ], a_ "/" "Back to playing" ]

                    Nothing ->
                        if me.player.claimed then
                            section [ class "card" ]
                                [ h2 [] [ text "Signed in" ]
                                , p [ class "muted" ]
                                    [ text
                                        ("Sign in as "
                                            ++ me.player.name
                                            ++ " with your password on any device to pick up your games and friends. If you change your name, sign in with the new one."
                                            ++ (if me.player.email == Nothing then
                                                    ""

                                                else
                                                    " Your old email still works too."
                                               )
                                        )
                                    ]
                                , button [ class "btn btn-ghost", E.onClick SignOut ] [ text "Sign out of this browser" ]
                                ]

                        else
                            viewAccountForm a
                ]


a_ : String -> String -> Html msg
a_ href label =
    a [ class "btn btn-primary", A.href href ] [ text label ]


viewAccountForm : AccountForm -> Html Msg
viewAccountForm a =
    section [ class "card account-form" ]
        [ div [ class "seg" ]
            [ button [ classList [ ( "on", a.mode == Claiming ) ], E.onClick (AccountMode Claiming) ] [ text "Claim a name" ]
            , button [ classList [ ( "on", a.mode == SigningIn ) ], E.onClick (AccountMode SigningIn) ] [ text "Sign in" ]
            ]
        , p [ class "muted" ]
            [ text
                (case a.mode of
                    Claiming ->
                        "Make your name yours alone. Friends can find you by it, and it keeps your games and friends on any device. There's no email, so remember your password: it can't be reset."

                    SigningIn ->
                        "Sign in with the name you claimed. If you saved your games with an email before, that works too. Games you've played in this browser move into it."
                )
            ]
        , Html.form [ class "stack", E.onSubmit SubmitAccount ]
            [ label [ A.for "account-name" ] [ text "Name" ]
            , input
                ([ A.id "account-name"
                 , A.value a.name
                 , E.onInput AccountName
                 , A.attribute "autocomplete" "username"
                 , A.attribute "autocapitalize" "off"
                 , A.attribute "spellcheck" "false"
                 , A.required True
                 ]
                    ++ (if a.mode == Claiming then
                            [ A.maxlength 24 ]

                        else
                            []
                       )
                )
                []
            , label [ A.for "password" ] [ text "Password" ]
            , input
                [ A.id "password"
                , A.type_ "password"
                , A.value a.password
                , E.onInput PasswordInput
                , A.required True
                , A.attribute "autocomplete"
                    (if a.mode == Claiming then
                        "new-password"

                     else
                        "current-password"
                    )
                , A.placeholder
                    (if a.mode == Claiming then
                        "At least 6 characters"

                     else
                        ""
                    )
                ]
                []
            , case a.error of
                Just e ->
                    p [ class "form-error" ] [ text e ]

                Nothing ->
                    text ""
            , button [ class "btn btn-primary btn-big", A.type_ "submit", A.disabled a.busy ]
                [ text
                    (case ( a.mode, a.busy ) of
                        ( _, True ) ->
                            "One moment…"

                        ( Claiming, False ) ->
                            "Claim it"

                        ( SigningIn, False ) ->
                            "Sign in"
                    )
                ]
            ]
        ]
