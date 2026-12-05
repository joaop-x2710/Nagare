-- Nagare: liga e desliga as miniaturas do thumbfast com o mpv aberto (script-message nagare-thumbs yes|no).
-- O thumbfast le as opcoes uma vez so, ao subir, e nao tem mensagem pra desligar. Quem decide se pede
-- miniatura e o uosc, pelo ultimo thumbfast-info que recebeu. Desligado, este script responde cada
-- thumbfast-info com um "disabled" e guarda o verdadeiro pra reenviar ao religar.
-- Sem pedido do uosc o thumbfast nao abre o 2o mpv: nada de trafego extra no torrent enquanto ele baixa.
local on, real = true, nil
local OFF = '{"width":0,"height":0,"disabled":true,"available":false,"nagare":true}'

local function send(json)
    mp.commandv("script-message", "thumbfast-info", json)
end

mp.register_script_message("thumbfast-info", function(json)
    if json == OFF then return end
    real = json
    if not on then send(OFF) end
end)

mp.register_script_message("nagare-thumbs", function(v)
    on = v == "yes"
    if on then
        if real then send(real) end
    else
        mp.commandv("script-message-to", "thumbfast", "clear")
        send(OFF)
    end
end)
